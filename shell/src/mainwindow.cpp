#include "mainwindow.h"

#include "audiometer.h"
#include "dialogs.h"
#include "icons.h"
#include "keyframegraph.h"
#include "paramslider.h"
#include "launcher.h"
#include "library.h"
#include "previewwidget.h"
#include "processutil.h"
#include "scopewidget.h"
#include "theme.h"
#include "timecode.h"
#include "timelinewidget.h"
#include "titlebar.h"

#include <algorithm>

#include <QAbstractItemView>
#include <QAbstractSpinBox>
#include <QAccessible>
#include <QAction>
#include <QApplication>
#include <QCheckBox>
#include <QClipboard>
#include <QCloseEvent>
#include <QCryptographicHash>
#include <QDesktopServices>
#include <functional>
#include <QComboBox>
#include <QCursor>
#include <QDateTime>
#include <QDir>
#include <QDockWidget>
#include <QDoubleSpinBox>
#include <QDragEnterEvent>
#include <QDragMoveEvent>
#include <QDropEvent>
#include <QEventLoop>
#include <QFile>
#include <QFileDialog>
#include <QFileInfo>
#include <QFontMetrics>
#include <QFrame>
#include <QGuiApplication>
#include <QHBoxLayout>
#include <QImage>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonValue>
#include <QKeyEvent>
#include <QLabel>
#include <QLayout>
#include <QSlider>
#include <QLineEdit>
#include <QListWidget>
#include <QMenu>
#include <QMenuBar>
#include <QMessageBox>
#include <QMimeData>
#include <QMouseEvent>
#include <QProcess>
#include <QPushButton>
#include <QResizeEvent>
#include <QScreen>
#include <QScrollArea>
#include <QScrollBar>
#include <QSet>
#include <QSettings>
#include <QShowEvent>
#include <QSignalBlocker>
#include <QSplitter>
#include <QStyleHints>
#include <QStackedWidget>
#include <QStandardPaths>
#include <QStatusBar>
#include <QStyle>
#include <QTabWidget>
#include <QTextStream>
#include <QTime>
#include <QToolBar>
#include <QToolButton>
#include <QUrl>
#include <QVBoxLayout>
#include <QWheelEvent>

#ifdef Q_OS_WIN
#include <qt_windows.h>
#endif

namespace {

void sendMouse(QWidget *widget, QEvent::Type type, const QPoint &pos,
               Qt::MouseButton button, Qt::MouseButtons buttons,
               Qt::KeyboardModifiers modifiers = Qt::NoModifier) {
    QMouseEvent event(type, QPointF(pos), QPointF(widget->mapToGlobal(pos)),
                      button, buttons, modifiers);
    QCoreApplication::sendEvent(widget, &event);
}

void dragMouse(QWidget *widget, const QPoint &from, const QPoint &to,
               Qt::KeyboardModifiers modifiers = Qt::NoModifier) {
    sendMouse(widget, QEvent::MouseButtonPress, from, Qt::LeftButton, Qt::LeftButton, modifiers);
    const QPoint mid((from.x() + to.x()) / 2, (from.y() + to.y()) / 2);
    sendMouse(widget, QEvent::MouseMove, mid, Qt::NoButton, Qt::LeftButton, modifiers);
    sendMouse(widget, QEvent::MouseMove, to, Qt::NoButton, Qt::LeftButton, modifiers);
    sendMouse(widget, QEvent::MouseButtonRelease, to, Qt::LeftButton, Qt::NoButton, modifiers);
}

void clickMouse(QWidget *widget, const QPoint &pos) {
    sendMouse(widget, QEvent::MouseButtonPress, pos, Qt::LeftButton, Qt::LeftButton);
    sendMouse(widget, QEvent::MouseButtonRelease, pos, Qt::LeftButton, Qt::NoButton);
}

const int kRoleTrack = Qt::UserRole;
const int kRoleClip = Qt::UserRole + 1;
const int kRoleIndex = Qt::UserRole + 2;
const int kRoleEffectId = Qt::UserRole + 3;
const int kRoleSourceId = Qt::UserRole + 4;
const int kRoleTransitionId = Qt::UserRole + 5;

// Built-in colour grade presets; values mirror `widevideo_core::color::presets`.
struct ColorPresetDef {
    const char *name;
    const char *label;
    double lift[3];
    double gamma[3];
    double gain[3];
};

const ColorPresetDef kColorPresets[] = {
    {"neutral", "Neutral", {0.0, 0.0, 0.0}, {1.0, 1.0, 1.0}, {1.0, 1.0, 1.0}},
    {"warm", "Warm Film", {0.02, 0.01, 0.0}, {1.02, 1.0, 0.97}, {1.08, 1.03, 0.94}},
    {"cool", "Cool", {-0.01, 0.0, 0.02}, {0.97, 1.0, 1.03}, {0.94, 1.02, 1.1}},
    {"teal-orange", "Teal & Orange", {-0.01, 0.02, 0.03}, {1.05, 1.0, 0.98}, {1.1, 1.02, 0.92}},
    {"film-fade", "Film Fade", {0.06, 0.05, 0.04}, {0.95, 0.97, 1.0}, {0.95, 0.95, 0.98}},
    {"high-contrast", "High Contrast", {-0.03, -0.03, -0.03}, {1.12, 1.12, 1.12}, {1.08, 1.08, 1.08}},
};

// Built-in motion presets; values mirror `widevideo_core::motion::motion_presets`.
struct MotionPresetDef {
    const char *name;
    const char *label;
    double zoom;
    double centerX;
    double centerY;
};

const MotionPresetDef kMotionPresets[] = {
    {"neutral", "Fit (Neutral)", 1.0, 0.5, 0.5},
    {"zoom-in", "Zoom In 1.25x", 1.25, 0.5, 0.5},
    {"punch-in", "Punch In 1.6x", 1.6, 0.5, 0.5},
    {"zoom-out", "Zoom Out 0.8x", 0.8, 0.5, 0.5},
    {"left", "Look Left 1.4x", 1.4, 0.42, 0.5},
    {"right", "Look Right 1.4x", 1.4, 0.58, 0.5},
    {"top", "Look Up 1.4x", 1.4, 0.5, 0.42},
    {"bottom", "Look Down 1.4x", 1.4, 0.5, 0.58},
};

bool parseMotionRect(const QString &rect, double *zoom, double *centerX, double *centerY) {
    const QStringList fields = rect.trimmed().split(QLatin1Char(':'));
    if (fields.size() < 2) {
        return false;
    }
    const QStringList pos = fields.at(0).split(QLatin1Char('/'));
    const QStringList size = fields.at(1).split(QLatin1Char('x'));
    if (pos.size() != 2 || size.size() != 2) {
        return false;
    }
    auto pct = [](const QString &text, double *out) {
        const QString trimmed = text.trimmed();
        if (!trimmed.endsWith(QLatin1Char('%'))) {
            return false;
        }
        bool ok = false;
        const double value = trimmed.left(trimmed.size() - 1).toDouble(&ok);
        if (!ok) {
            return false;
        }
        *out = value;
        return true;
    };
    double x = 0.0, y = 0.0, w = 0.0, h = 0.0;
    if (!pct(pos.at(0), &x) || !pct(pos.at(1), &y) || !pct(size.at(0), &w) || !pct(size.at(1), &h)
        || w <= 0.0 || h <= 0.0) {
        return false;
    }
    *zoom = 100.0 / w;
    *centerX = (x + w / 2.0) / 100.0;
    *centerY = (y + h / 2.0) / 100.0;
    return true;
}

QString formatEffectParams(const QJsonObject &params) {
    QStringList parts;
    for (auto it = params.begin(); it != params.end(); ++it) {
        QString value;
        if (it.value().isBool()) {
            value = it.value().toBool() ? QStringLiteral("true") : QStringLiteral("false");
        } else if (it.value().isDouble()) {
            value = QString::number(it.value().toDouble(), 'g', 10);
        } else {
            value = it.value().toString();
        }
        parts.append(QStringLiteral("%1=%2").arg(it.key(), value));
    }
    return parts.join(QStringLiteral(", "));
}

QJsonObject findTrackObject(const QJsonObject &status, const QString &trackId) {
    const QJsonArray tracks = status.value(QStringLiteral("tracks")).toArray();
    for (const QJsonValue &value : tracks) {
        const QJsonObject track = value.toObject();
        if (track.value(QStringLiteral("id")).toString() == trackId) {
            return track;
        }
    }
    return QJsonObject();
}

QJsonObject findClipObject(const QJsonObject &status, const QString &trackId, const QString &clipId) {
    const QJsonObject track = findTrackObject(status, trackId);
    const QJsonArray clips = track.value(QStringLiteral("clips")).toArray();
    for (const QJsonValue &value : clips) {
        const QJsonObject clip = value.toObject();
        if (clip.value(QStringLiteral("id")).toString() == clipId) {
            return clip;
        }
    }
    return QJsonObject();
}

bool effectIdExists(const QJsonObject &status, const QString &effectId) {
    const QJsonArray tracks = status.value(QStringLiteral("tracks")).toArray();
    for (const QJsonValue &trackValue : tracks) {
        const QJsonObject track = trackValue.toObject();
        for (const QJsonValue &fx : track.value(QStringLiteral("effects")).toArray()) {
            if (fx.toObject().value(QStringLiteral("id")).toString() == effectId) {
                return true;
            }
        }
        for (const QJsonValue &clipValue : track.value(QStringLiteral("clips")).toArray()) {
            const QJsonArray effects = clipValue.toObject().value(QStringLiteral("effects")).toArray();
            for (const QJsonValue &fx : effects) {
                if (fx.toObject().value(QStringLiteral("id")).toString() == effectId) {
                    return true;
                }
            }
        }
    }
    return false;
}

/// True when `session.recovery` shows damage or doubt worth a prompt. A clean
/// close leaves a current autosave behind; that alone never interrupts a reopen.
bool needsRecoveryDialog(const QJsonObject &recovery) {
    if (recovery.value(QStringLiteral("torn_journal_bytes")).toInt() > 0) {
        return true;
    }
    if (recovery.value(QStringLiteral("working_stale")).toBool()) {
        return true;
    }
    if (!recovery.value(QStringLiteral("stale_temp_files")).toArray().isEmpty()) {
        return true;
    }
    if (recovery.value(QStringLiteral("lock")).toObject().value(QStringLiteral("stale")).toBool()) {
        return true;
    }
    const QJsonValue autosave = recovery.value(QStringLiteral("autosave"));
    if (autosave.isObject() && !recovery.value(QStringLiteral("autosave_current")).toBool()) {
        return true;
    }
    return false;
}

// Largest size up to `desired` that still fits inside `available`.
QSize fittedWindowSize(const QSize &desired, const QSize &available) {
    return QSize(qMin(desired.width(), qMax(1, available.width())),
                 qMin(desired.height(), qMax(1, available.height())));
}

// Single-line label for project, clip and profile names. It asks the layout
// for the width of its full text so the whole value shows when there is room,
// but its minimum width stays small so a long name never raises the window's
// minimum size past the screen. When the panel is narrow it shows the text
// elided with an ellipsis instead of disappearing.
class ElidedLabel : public QLabel {
public:
    explicit ElidedLabel(QWidget *parent = nullptr) : QLabel(parent) {}

    void setFullText(const QString &text) {
        if (m_full == text) {
            return;
        }
        m_full = text;
        refit();
    }
    QString fullText() const { return m_full; }

    QSize sizeHint() const override {
        const QSize base = QLabel::sizeHint();
        const int fullWidth = fontMetrics().horizontalAdvance(m_full) + kHorizontalPadding;
        return QSize(qMax(base.width(), fullWidth), base.height());
    }
    QSize minimumSizeHint() const override {
        const QSize base = QLabel::minimumSizeHint();
        return QSize(qMin(base.width(), kMinimumWidth), base.height());
    }

protected:
    void resizeEvent(QResizeEvent *event) override {
        QLabel::resizeEvent(event);
        refit();
    }
    void changeEvent(QEvent *event) override {
        QLabel::changeEvent(event);
        if (event->type() == QEvent::FontChange || event->type() == QEvent::StyleChange
            || event->type() == QEvent::Polish) {
            refit();
        }
    }

private:
    // `viewerMeta` and `viewerDoc` carry 8px horizontal padding in the theme.
    static constexpr int kHorizontalPadding = 16;
    static constexpr int kMinimumWidth = 56;

    void refit() {
        if (m_refitting) {
            return;
        }
        m_refitting = true;
        const int available = qMax(0, width() - kHorizontalPadding);
        const QString shown = available > 0
            ? fontMetrics().elidedText(m_full, Qt::ElideRight, available)
            : QString();
        if (QLabel::text() != shown) {
            QLabel::setText(shown);
        }
        m_refitting = false;
    }

    QString m_full;
    bool m_refitting = false;
};

// Right-aligned readout that can shrink below its text width without
// changing its text(), so the source viewer's In/Out range never raises the
// window's minimum width past a small readout. It keeps enough width for the
// clip length and, when marks are set, clips at the left edge so the frame
// count at the end stays visible.
class ShrinkableLabel : public QLabel {
public:
    using QLabel::QLabel;

    QSize minimumSizeHint() const override {
        const QSize base = QLabel::minimumSizeHint();
        return QSize(kMinimumWidth, base.height());
    }

private:
    static constexpr int kMinimumWidth = 96;
};

void setElidedLabelText(QLabel *label, const QString &text) {
    if (!label) {
        return;
    }
    if (auto *elided = dynamic_cast<ElidedLabel *>(label)) {
        elided->setFullText(text);
    } else {
        label->setText(text);
    }
}

void stylePanelLayout(QLayout *layout, int comfortable = 8) {
    if (!layout) {
        return;
    }
    layout->setProperty("panelLayout", true);
    layout->setProperty("panelComfortable", comfortable);
    const int margin = Theme::compactDensity() ? qMax(3, comfortable - 3) : comfortable;
    layout->setContentsMargins(margin, margin, margin, margin);
}

} // namespace

MainWindow::MainWindow(QWidget *parent)
    : QMainWindow(parent) {
    if (auto *app = qobject_cast<QApplication *>(QCoreApplication::instance())) {
        Theme::applyStored(*app);
    }
    m_themeDark = Theme::isDark();
    if (QStyleHints *hints = QGuiApplication::styleHints()) {
        connect(hints, &QStyleHints::colorSchemeChanged, this, [this](Qt::ColorScheme) {
            if (Theme::storedPreference() != QLatin1String("system")) {
                return;
            }
            const bool dark = Theme::resolveDark(QStringLiteral("system"));
            if (dark != m_themeDark) {
                applyThemeAppearance(dark, Theme::compactDensity(), QString());
            }
        });
    }
    setWindowTitle(QStringLiteral("wide.video"));
    resize(1440, 900);
    // Frameless window with a custom title bar: traffic-light controls plus
    // the inline menu bar and icon toolbar share one compact top strip.
    setWindowFlag(Qt::FramelessWindowHint, true);
    // Dropping a .kdenlive project anywhere on the editor opens it.
    setAcceptDrops(true);
    m_recentCommands = QSettings().value(QStringLiteral("commands/recent")).toStringList();
    m_menuBar = new QMenuBar(this);
    m_titleBar = new WindowTitleBar(m_menuBar, this);
    setMenuWidget(m_titleBar);
    m_useProxies = QSettings().value(QStringLiteral("playback/proxies"), true).toBool();

    // FCP-inspired single viewer: a Source/Project segment in the header
    // switches one panel between the selected Library clip and the timeline
    // at the playhead. Source mode adds the In/Out strip below the picture.
    auto *viewersHost = new QWidget(this);
    viewersHost->setObjectName(QStringLiteral("viewersHost"));
    auto *viewersLayout = new QHBoxLayout(viewersHost);
    viewersLayout->setContentsMargins(0, 0, 0, 0);
    viewersLayout->setSpacing(0);
    auto *panel = new QWidget(viewersHost);
    panel->setObjectName(QStringLiteral("viewerPanel"));
    panel->setAttribute(Qt::WA_StyledBackground, true);
    m_viewerPanel = panel;
    auto *panelLayout = new QVBoxLayout(panel);
    panelLayout->setContentsMargins(0, 0, 0, 0);
    panelLayout->setSpacing(0);
    // Viewer header row: Source/Project toggle, profile metadata, then the
    // active clip or project title and the View menu.
    auto *headerBar = new QWidget(panel);
    headerBar->setObjectName(QStringLiteral("viewerHeader"));
    auto *headerLayout = new QHBoxLayout(headerBar);
    headerLayout->setContentsMargins(0, 0, 0, 0);
    headerLayout->setSpacing(0);
    auto *modeSwitch = new QWidget(headerBar);
    modeSwitch->setObjectName(QStringLiteral("viewerModeSwitch"));
    auto *modeLayout = new QHBoxLayout(modeSwitch);
    modeLayout->setContentsMargins(8, 4, 4, 4);
    modeLayout->setSpacing(2);
    auto makeModeButton = [&](const QString &text, const QString &name, const QString &tip) {
        auto *button = new QToolButton(modeSwitch);
        button->setObjectName(name);
        button->setText(text);
        button->setCheckable(true);
        button->setCursor(Qt::PointingHandCursor);
        button->setToolTip(tip);
        button->setAccessibleName(text);
        button->setAccessibleDescription(tip);
        modeLayout->addWidget(button);
        return button;
    };
    m_btnViewerSource = makeModeButton(
        QStringLiteral("Source"), QStringLiteral("viewerModeSource"),
        QStringLiteral("Source viewer: preview the selected Library clip and set In/Out marks"));
    m_btnViewerProject = makeModeButton(
        QStringLiteral("Project"), QStringLiteral("viewerModeProject"),
        QStringLiteral("Project viewer: preview the timeline at the playhead"));
    m_btnViewerProject->setChecked(true);
    headerLayout->addWidget(modeSwitch);
    // Metadata and document names grow with the project and clip names, so
    // they show elided when the viewer is narrow rather than raising the
    // window's minimum width.
    m_viewerMeta = new ElidedLabel(headerBar);
    m_viewerMeta->setObjectName(QStringLiteral("viewerMeta"));
    headerLayout->addWidget(m_viewerMeta);
    headerLayout->addStretch(1);
    m_viewerSourceDoc = new ElidedLabel(headerBar);
    m_viewerSourceDoc->setObjectName(QStringLiteral("viewerDoc"));
    m_viewerSourceDoc->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
    headerLayout->addWidget(m_viewerSourceDoc);
    m_viewerProjectDoc = new ElidedLabel(headerBar);
    m_viewerProjectDoc->setObjectName(QStringLiteral("viewerDoc"));
    m_viewerProjectDoc->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
    headerLayout->addWidget(m_viewerProjectDoc);
    m_viewerZoomLabel = new QLabel(QStringLiteral("Fit"), headerBar);
    m_viewerZoomLabel->setObjectName(QStringLiteral("viewerZoom"));
    m_viewerZoomLabel->setToolTip(QStringLiteral("Viewer zoom; change it from the View menu or drag a zoomed picture to pan"));
    m_viewerZoomLabel->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
    headerLayout->addWidget(m_viewerZoomLabel);
    // The reference viewer header ends with a "View" menu affordance.
    auto *viewMenuButton = new QToolButton(headerBar);
    viewMenuButton->setObjectName(QStringLiteral("viewerViewMenu"));
    viewMenuButton->setText(QStringLiteral("View"));
    viewMenuButton->setToolTip(QStringLiteral("Show or hide the Library, Inspector and Timeline"));
    viewMenuButton->setAccessibleName(QStringLiteral("View"));
    viewMenuButton->setAccessibleDescription(
        QStringLiteral("Show or hide the Library, Inspector and Timeline"));
    viewMenuButton->setPopupMode(QToolButton::InstantPopup);
    viewMenuButton->setToolButtonStyle(Qt::ToolButtonTextOnly);
    viewMenuButton->setCursor(Qt::PointingHandCursor);
    headerLayout->addWidget(viewMenuButton);
    panelLayout->addWidget(headerBar);

    m_viewerStack = new QStackedWidget(panel);
    m_viewerStack->setObjectName(QStringLiteral("viewerStack"));
    auto *sourcePage = new QWidget(m_viewerStack);
    sourcePage->setObjectName(QStringLiteral("sourceViewerPage"));
    auto *sourcePageLayout = new QVBoxLayout(sourcePage);
    sourcePageLayout->setContentsMargins(0, 0, 0, 0);
    sourcePageLayout->setSpacing(0);
    m_sourcePreview = new PreviewWidget(sourcePage);
    m_sourcePreview->setObjectName(QStringLiteral("sourceViewer"));
    m_sourcePreview->setCompact(true);
    m_sourcePreview->showMessage(QStringLiteral("Select a clip in the Library to preview it here"));
    m_sourcePreview->setEmptyAction(QStringLiteral("Import Media"));
    sourcePageLayout->addWidget(m_sourcePreview, 1);
    // Source-viewer strip: step / mark In / mark Out / clear. Marks live in
    // the shell (in-memory, per bin source) and bound what Insert/Overwrite
    // places on the timeline; they never modify the project itself.
    auto *sourceControls = new QWidget(sourcePage);
    sourceControls->setObjectName(QStringLiteral("sourceControls"));
    auto *sourceControlsLayout = new QHBoxLayout(sourceControls);
    sourceControlsLayout->setContentsMargins(8, 4, 8, 6);
    sourceControlsLayout->setSpacing(4);
    auto makeSourceButton = [&](const QString &text, const QString &name, const QString &iconName,
                                const QString &tip, bool textBeside) {
        auto *button = new QToolButton(sourceControls);
        button->setObjectName(name);
        button->setText(text);
        Icons::setButtonIcon(button, iconName, 16, textBeside);
        button->setToolTip(tip);
        button->setAccessibleName(text.isEmpty() ? tip : text);
        button->setAccessibleDescription(tip);
        button->setAutoRaise(true);
        button->setCursor(Qt::PointingHandCursor);
        sourceControlsLayout->addWidget(button);
        return button;
    };
    m_btnSourcePrev = makeSourceButton(QString(), QStringLiteral("sourceStepBack"),
                                       QStringLiteral("chevron-left"),
                                       QStringLiteral("Previous source frame"), false);
    m_btnSourceIn = makeSourceButton(QStringLiteral("In"), QStringLiteral("sourceMarkIn"),
                                     QStringLiteral("log-in"),
                                     QStringLiteral("Mark In at the current source frame (I)"), true);
    m_btnSourceOut = makeSourceButton(QStringLiteral("Out"), QStringLiteral("sourceMarkOut"),
                                      QStringLiteral("log-out"),
                                      QStringLiteral("Mark Out at the current source frame (O)"), true);
    m_btnSourceClear = makeSourceButton(QStringLiteral("Clear"), QStringLiteral("sourceClearRange"),
                                        QStringLiteral("x"),
                                        QStringLiteral("Clear the source In/Out marks"), true);
    m_btnSourceNext = makeSourceButton(QString(), QStringLiteral("sourceStepForward"),
                                       QStringLiteral("chevron-right"),
                                       QStringLiteral("Next source frame"), false);
    m_sourceRangeLabel = new ShrinkableLabel(QStringLiteral("No source selected"), sourceControls);
    m_sourceRangeLabel->setObjectName(QStringLiteral("viewerRange"));
    m_sourceRangeLabel->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
    m_sourceRangeLabel->setMinimumWidth(0);
    sourceControlsLayout->addWidget(m_sourceRangeLabel, 1);
    connect(m_btnSourcePrev, &QToolButton::clicked, this, [this] { sourceStep(-1); });
    connect(m_btnSourceNext, &QToolButton::clicked, this, [this] { sourceStep(1); });
    connect(m_btnSourceIn, &QToolButton::clicked, this, [this] { sourceMarkIn(); });
    connect(m_btnSourceOut, &QToolButton::clicked, this, [this] { sourceMarkOut(); });
    connect(m_btnSourceClear, &QToolButton::clicked, this, [this] { clearSourceMarks(); });
    sourcePageLayout->addWidget(sourceControls);
    m_viewerStack->addWidget(sourcePage);
    m_preview = new PreviewWidget(m_viewerStack);
    m_preview->setObjectName(QStringLiteral("projectViewer"));
    m_preview->setEmptyAction(QStringLiteral("Open Project"));
    m_viewerStack->addWidget(m_preview);
    connect(m_preview, &PreviewWidget::zoomChanged, this, [this](int) { updateViewerZoomLabel(); });
    connect(m_sourcePreview, &PreviewWidget::zoomChanged, this, [this](int) { updateViewerZoomLabel(); });
    connect(m_preview, &PreviewWidget::retryRequested, this, &MainWindow::retryPlayback);
    connect(m_sourcePreview, &PreviewWidget::emptyActionRequested, this, [this] { chooseMedia(); });
    connect(m_preview, &PreviewWidget::emptyActionRequested, this, [this] {
        if (m_session.sessionDir().isEmpty()) {
            chooseProject();
        } else {
            chooseMedia();
        }
    });
    m_preview->installEventFilter(this);
    m_sourcePreview->installEventFilter(this);
    panelLayout->addWidget(m_viewerStack, 1);
    viewersLayout->addWidget(panel);
    setCentralWidget(viewersHost);
    setElidedLabelText(m_viewerSourceDoc, QStringLiteral("No clip selected"));
    setElidedLabelText(m_viewerMeta, QStringLiteral("Stereo"));
    connect(m_btnViewerSource, &QToolButton::clicked, this, [this] { setViewerMode(true); });
    connect(m_btnViewerProject, &QToolButton::clicked, this, [this] { setViewerMode(false); });
    setViewerMode(false);

    // Held Alt peeks at the other Source/Project viewer; releasing restores it.
    qApp->installEventFilter(this);
    m_peekTimer.setSingleShot(true);
    m_peekTimer.setInterval(280);
    connect(&m_peekTimer, &QTimer::timeout, this, [this] {
        m_peekPending = false;
        if (!m_peekAltHeld || m_peekActive) {
            return;
        }
        const QWidget *focus = QApplication::focusWidget();
        const bool typing = qobject_cast<const QLineEdit *>(focus)
            || qobject_cast<const QAbstractSpinBox *>(focus)
            || (focus && focus->inherits("QTextEdit"))
            || (focus && focus->inherits("QPlainTextEdit"));
        if (typing || QApplication::activeModalWidget()) {
            return;
        }
        if (!isActiveWindow() && !m_smokeMode) {
            return;
        }
        m_peekPrevious = m_sourceViewerShown;
        m_peekActive = true;
        setViewerMode(!m_peekPrevious);
        statusBar()->showMessage(m_peekPrevious ? QStringLiteral("Peeking at Project viewer")
                                                : QStringLiteral("Peeking at Source viewer"),
                                 1200);
    });

    // Timeline dock: widget plus a horizontal scrollbar for zoomed views.
    auto *timelineDock = new QDockWidget(QStringLiteral("Timeline"), this);
    timelineDock->setObjectName(QStringLiteral("timelineDock"));
    auto *timelineHost = new QWidget(timelineDock);
    timelineHost->setObjectName(QStringLiteral("timelineHost"));
    timelineHost->setAttribute(Qt::WA_StyledBackground, true);
    m_timelineHost = timelineHost;
    auto *timelineLayout = new QVBoxLayout(timelineHost);
    timelineLayout->setContentsMargins(0, 0, 0, 0);
    timelineLayout->setSpacing(0);
    m_timeline = new TimelineWidget(timelineHost);
    m_timelineScroll = new QScrollBar(Qt::Horizontal, timelineHost);
    m_timelineScroll->setEnabled(false);
    timelineLayout->addWidget(m_timeline);
    timelineLayout->addWidget(m_timelineScroll);
    timelineDock->setWidget(timelineHost);
    // Reference layout has no dock title text; the panels read by their own
    // headers and the timeline toolbar row.
    auto *timelineTitle = new QWidget(timelineDock);
    timelineTitle->setFixedHeight(0);
    timelineDock->setTitleBarWidget(timelineTitle);
    timelineDock->setFeatures(QDockWidget::NoDockWidgetFeatures);
    addDockWidget(Qt::BottomDockWidgetArea, timelineDock);

    // Library dock (left): media library with thumbnail grid, kind filter and search.
    auto *binDock = new QDockWidget(QStringLiteral("Library"), this);
    binDock->setObjectName(QStringLiteral("binDock"));
    auto *binHost = new QWidget(binDock);
    binHost->setObjectName(QStringLiteral("libraryPanel"));
    binHost->setAttribute(Qt::WA_StyledBackground, true);
    m_libraryPanel = binHost;
    auto *binLayout = new QVBoxLayout(binHost);
    stylePanelLayout(binLayout, 6);
    binLayout->setSpacing(6);
    // Every icon-only button shows its label as a tooltip on hover and keeps
    // an accessible name for keyboard and screen-reader users.
    auto makeLibraryButton = [&](const QString &objectName, const QString &iconName,
                                 const QString &tip) {
        auto *button = new QPushButton(binHost);
        button->setObjectName(objectName);
        button->setProperty("iconOnly", true);
        button->setFixedSize(28, 26);
        Icons::setButtonIcon(button, iconName, 15, false);
        button->setToolTip(tip);
        button->setAccessibleName(tip);
        button->setAccessibleDescription(tip);
        button->setCursor(Qt::PointingHandCursor);
        return button;
    };
    auto *binActionRow = new QHBoxLayout();
    binActionRow->setSpacing(3);
    auto *btnImport = makeLibraryButton(QStringLiteral("libraryImportButton"),
                                         QStringLiteral("upload"),
                                         QStringLiteral("Import: probe a media file and add it to the library"));
    binActionRow->addWidget(btnImport);
    binActionRow->addSpacing(4);
    m_btnFavorite = makeLibraryButton(QStringLiteral("libraryFavoriteButton"),
                                      QStringLiteral("star"),
                                      QStringLiteral("Favorite: toggle the favorite star on the selected source (F)"));
    binActionRow->addWidget(m_btnFavorite);
    m_btnKeywords = makeLibraryButton(QStringLiteral("libraryKeywordsButton"),
                                      QStringLiteral("tags"),
                                      QStringLiteral("Keywords: edit keywords for the selected source"));
    binActionRow->addWidget(m_btnKeywords);
    binActionRow->addSpacing(4);
    m_librarySort = new QToolButton(binHost);
    m_librarySort->setObjectName(QStringLiteral("librarySort"));
    m_librarySort->setProperty("iconOnly", true);
    m_librarySort->setFixedSize(28, 26);
    m_librarySort->setPopupMode(QToolButton::InstantPopup);
    m_librarySort->setToolTip(QStringLiteral("Sort the library by name, duration, date added, favorite or proxy state"));
    m_librarySort->setAccessibleName(QStringLiteral("Sort the library"));
    Icons::setButtonIcon(m_librarySort, QStringLiteral("list"), 15, false);
    m_librarySort->setCursor(Qt::PointingHandCursor);
    m_librarySortMenu = new QMenu(m_librarySort);
    const QStringList sortLabels = {
        QStringLiteral("Library Order"), QStringLiteral("Name"), QStringLiteral("Duration"),
        QStringLiteral("Date Added"), QStringLiteral("Favorite"), QStringLiteral("Proxy State")};
    for (int i = 0; i < sortLabels.size(); ++i) {
        QAction *action = m_librarySortMenu->addAction(sortLabels.at(i));
        action->setCheckable(true);
        action->setData(i);
        m_librarySortActions[i] = action;
        connect(action, &QAction::triggered, this, [this, i](bool) { setLibrarySortMode(i); });
    }
    m_librarySort->setMenu(m_librarySortMenu);
    binActionRow->addWidget(m_librarySort);
    m_libraryUnusedOnly = new QToolButton(binHost);
    m_libraryUnusedOnly->setObjectName(QStringLiteral("libraryUnusedOnly"));
    m_libraryUnusedOnly->setText(QStringLiteral("Unused"));
    m_libraryUnusedOnly->setCheckable(true);
    m_libraryUnusedOnly->setFixedHeight(26);
    m_libraryUnusedOnly->setToolTip(QStringLiteral("Unused only: show only sources that no timeline clip references"));
    m_libraryUnusedOnly->setAccessibleName(QStringLiteral("Unused only: show only sources not used on the timeline"));
    m_libraryUnusedOnly->setCursor(Qt::PointingHandCursor);
    binActionRow->addWidget(m_libraryUnusedOnly);
    m_librarySortMode = qBound(0, QSettings().value(QStringLiteral("library/sort"), 0).toInt(), 5);
    for (int i = 0; i < 6; ++i) {
        if (m_librarySortActions[i]) {
            m_librarySortActions[i]->setChecked(i == m_librarySortMode);
        }
    }
    binActionRow->addStretch(1);
    auto *btnInsert = makeLibraryButton(QStringLiteral("libraryInsertButton"),
                                        QStringLiteral("arrow-down-to-line"),
                                        QStringLiteral("Insert: place the selected source at the playhead, shifting later clips right"));
    binActionRow->addWidget(btnInsert);
    auto *btnOverwrite = makeLibraryButton(QStringLiteral("libraryOverwriteButton"),
                                           QStringLiteral("replace"),
                                           QStringLiteral("Overwrite: replace the active track at the playhead with the selected source"));
    binActionRow->addWidget(btnOverwrite);
    binLayout->addLayout(binActionRow);

    auto *binFilterRow = new QHBoxLayout();
    binFilterRow->setSpacing(6);
    m_libraryKind = new QComboBox(binHost);
    m_libraryKind->setToolTip(QStringLiteral("Filter the library by media kind"));
    m_libraryKind->addItems({QStringLiteral("All"), QStringLiteral("Video"), QStringLiteral("Audio"),
                             QStringLiteral("Generators"), QStringLiteral("Titles")});
    m_libraryKind->setSizeAdjustPolicy(QComboBox::AdjustToContents);
    m_libraryFavoritesOnly = new QToolButton(binHost);
    m_libraryFavoritesOnly->setObjectName(QStringLiteral("libraryFavoritesOnly"));
    m_libraryFavoritesOnly->setProperty("iconOnly", true);
    m_libraryFavoritesOnly->setFixedSize(28, 26);
    m_libraryFavoritesOnly->setCheckable(true);
    m_libraryFavoritesOnly->setToolTip(QStringLiteral("Favorites only: show only favorite sources"));
    // A filter glyph, not a second star, so it does not read as the Favorite
    // toggle above it.
    Icons::setButtonIcon(m_libraryFavoritesOnly, QStringLiteral("list-filter"), 15, false);
    m_libraryFavoritesOnly->setAccessibleName(QStringLiteral("Favorites only: show only favorite sources"));
    m_libraryFavoritesOnly->setAccessibleDescription(QStringLiteral("Show only favorite sources"));
    m_libraryFavoritesOnly->setCursor(Qt::PointingHandCursor);
    m_binFilter = new QLineEdit(binHost);
    m_binFilter->setPlaceholderText(QStringLiteral("Search"));
    m_binFilter->setToolTip(QStringLiteral("Filter the library by title, id or keywords"));
    m_binFilter->setClearButtonEnabled(true);
    binFilterRow->addWidget(m_libraryKind);
    binFilterRow->addWidget(m_libraryFavoritesOnly);
    binFilterRow->addWidget(m_binFilter, 1);
    binLayout->addLayout(binFilterRow);
    m_bin = new QListWidget(binHost);
    m_bin->setObjectName(QStringLiteral("libraryGrid"));
    m_bin->setViewMode(QListView::IconMode);
    m_bin->setResizeMode(QListView::Adjust);
    m_bin->setMovement(QListView::Static);
    m_bin->setUniformItemSizes(true);
    m_bin->setSpacing(2);
    m_bin->setMouseTracking(true);
    m_bin->setSelectionMode(QAbstractItemView::ExtendedSelection);
    m_bin->setItemDelegate(new Library::LibraryDelegate(m_bin));
    m_bin->setMinimumWidth(300);
    m_bin->setToolTip(QStringLiteral("Media library: select a clip to preview it in the source viewer"));
    m_bin->setContextMenuPolicy(Qt::CustomContextMenu);
    // Dropping Explorer files on the grid imports them into the library.
    m_bin->setAcceptDrops(true);
    m_bin->viewport()->setAcceptDrops(true);
    m_libraryStack = new QStackedWidget(binHost);
    m_libraryStack->setObjectName(QStringLiteral("libraryStack"));
    m_libraryStack->addWidget(m_bin);
    m_libraryEmptyPage = new QWidget(m_libraryStack);
    m_libraryEmptyPage->setObjectName(QStringLiteral("libraryEmpty"));
    m_libraryEmptyPage->setMinimumWidth(300);
    m_libraryEmptyPage->setAcceptDrops(true);
    m_libraryEmptyPage->installEventFilter(this);
    auto *libraryEmptyLayout = new QVBoxLayout(m_libraryEmptyPage);
    libraryEmptyLayout->setContentsMargins(20, 20, 20, 20);
    libraryEmptyLayout->setSpacing(8);
    libraryEmptyLayout->addStretch(1);
    auto *libraryEmptyTitle = new QLabel(QStringLiteral("No media yet"), m_libraryEmptyPage);
    libraryEmptyTitle->setObjectName(QStringLiteral("libraryEmptyTitle"));
    libraryEmptyTitle->setAlignment(Qt::AlignCenter);
    libraryEmptyLayout->addWidget(libraryEmptyTitle);
    auto *libraryEmptyHint = new QLabel(
        QStringLiteral("Import video or audio, or drag files here to start editing."),
        m_libraryEmptyPage);
    libraryEmptyHint->setObjectName(QStringLiteral("hintLabel"));
    libraryEmptyHint->setWordWrap(true);
    libraryEmptyHint->setAlignment(Qt::AlignCenter);
    libraryEmptyLayout->addWidget(libraryEmptyHint);
    auto *libraryEmptyImport = new QPushButton(QStringLiteral("Import Media"), m_libraryEmptyPage);
    libraryEmptyImport->setObjectName(QStringLiteral("libraryEmptyImport"));
    libraryEmptyImport->setToolTip(QStringLiteral("Import media files into this project's Library"));
    Icons::setButtonIcon(libraryEmptyImport, QStringLiteral("plus"), 14);
    connect(libraryEmptyImport, &QPushButton::clicked, this, &MainWindow::chooseMedia);
    libraryEmptyLayout->addWidget(libraryEmptyImport, 0, Qt::AlignHCenter);
    libraryEmptyLayout->addStretch(1);
    m_libraryStack->addWidget(m_libraryEmptyPage);
    m_libraryStack->setCurrentWidget(m_bin);
    binLayout->addWidget(m_libraryStack, 1);
    m_libraryDetails = new QLabel(QStringLiteral("Select a clip to see its media details"), binHost);
    m_libraryDetails->setObjectName(QStringLiteral("libraryDetails"));
    m_libraryDetails->setWordWrap(true);
    m_libraryDetails->setTextInteractionFlags(Qt::TextSelectableByMouse);
    m_libraryDetails->setSizePolicy(QSizePolicy::Preferred, QSizePolicy::Minimum);
    binLayout->addWidget(m_libraryDetails);
    binDock->setWidget(binHost);
    auto *binTitle = new QWidget(binDock);
    binTitle->setFixedHeight(0);
    binDock->setTitleBarWidget(binTitle);
    binDock->setFeatures(QDockWidget::NoDockWidgetFeatures);
    addDockWidget(Qt::LeftDockWidgetArea, binDock);

    // Inspector dock (right): one calm panel with tabs for the effect stack,
    // history, AI approvals and named snapshots/backups.
    auto *inspectorDock = new QDockWidget(QStringLiteral("Inspector"), this);
    inspectorDock->setObjectName(QStringLiteral("inspectorDock"));
    m_inspectorTabs = new QTabWidget(inspectorDock);
    m_inspectorTabs->setObjectName(QStringLiteral("inspectorTabs"));
    m_inspectorTabs->setAttribute(Qt::WA_StyledBackground, true);
    m_inspectorTabs->setDocumentMode(true);
    m_inspectorTabs->setMinimumWidth(280);
    // Every inspector page sits in a scroll area so a tall or wide page (the
    // scopes panel, a long render queue) never raises the editor's minimum
    // size above what the display can show; the page scrolls instead.
    const auto addInspectorTab = [this](QWidget *page, const QString &title) {
        auto *scroll = new QScrollArea(m_inspectorTabs);
        scroll->setObjectName(QStringLiteral("inspectorScroll"));
        scroll->setWidgetResizable(true);
        scroll->setFrameShape(QFrame::NoFrame);
        scroll->setHorizontalScrollBarPolicy(Qt::ScrollBarAsNeeded);
        scroll->viewport()->setAutoFillBackground(false);
        scroll->setWidget(page);
        m_inspectorTabs->addTab(scroll, title);
    };

    // Effects tab.
    auto *effectsHost = new QWidget(m_inspectorTabs);
    auto *effectsLayout = new QVBoxLayout(effectsHost);
    stylePanelLayout(effectsLayout);
    effectsLayout->setSpacing(8);
    m_effectsList = new QListWidget(effectsHost);
    m_effectsList->setToolTip(QStringLiteral("Double-click an effect to edit it"));
    effectsLayout->addWidget(m_effectsList, 1);
    m_effectsEmpty = new QWidget(effectsHost);
    m_effectsEmpty->setObjectName(QStringLiteral("effectsEmpty"));
    auto *effectsEmptyLayout = new QVBoxLayout(m_effectsEmpty);
    effectsEmptyLayout->setContentsMargins(8, 16, 8, 16);
    effectsEmptyLayout->setSpacing(8);
    effectsEmptyLayout->addStretch(1);
    auto *effectsEmptyLabel = new QLabel(
        QStringLiteral("No effects on the selected clip or track"), m_effectsEmpty);
    effectsEmptyLabel->setObjectName(QStringLiteral("hintLabel"));
    effectsEmptyLabel->setWordWrap(true);
    effectsEmptyLabel->setAlignment(Qt::AlignCenter);
    effectsEmptyLayout->addWidget(effectsEmptyLabel);
    auto *effectsEmptyAdd = new QPushButton(QStringLiteral("Add Effect"), m_effectsEmpty);
    effectsEmptyAdd->setObjectName(QStringLiteral("effectsEmptyAdd"));
    Icons::setButtonIcon(effectsEmptyAdd, QStringLiteral("plus"), 14);
    connect(effectsEmptyAdd, &QPushButton::clicked, this, &MainWindow::addEffect);
    effectsEmptyLayout->addWidget(effectsEmptyAdd, 0, Qt::AlignHCenter);
    effectsEmptyLayout->addStretch(1);
    m_effectsEmpty->hide();
    effectsLayout->addWidget(m_effectsEmpty, 1);
    auto *effectsButtons = new QHBoxLayout();
    effectsButtons->setSpacing(6);
    auto *btnAddEffect = new QPushButton(QStringLiteral("Add…"), effectsHost);
    auto *btnEditEffect = new QPushButton(QStringLiteral("Edit…"), effectsHost);
    auto *btnRemoveEffect = new QPushButton(QStringLiteral("Remove"), effectsHost);
    Icons::setButtonIcon(btnAddEffect, QStringLiteral("plus"), 14);
    Icons::setButtonIcon(btnEditEffect, QStringLiteral("pencil"), 14);
    Icons::setButtonIcon(btnRemoveEffect, QStringLiteral("trash-2"), 14);
    effectsButtons->addWidget(btnAddEffect);
    effectsButtons->addWidget(btnEditEffect);
    effectsButtons->addWidget(btnRemoveEffect);
    effectsLayout->addLayout(effectsButtons);
    addInspectorTab(effectsHost, QStringLiteral("Effects"));

    // Shared Inspector helpers: small icon-only reset buttons for individual
    // parameters, and a ParamSlider paired with each numeric spin box.
    // Slider drags schedule a debounced commit and a live preview; Shift is
    // fine, Ctrl is coarse, and double-click opens exact numeric entry.
    const auto makeRowReset = [](QWidget *parent, const QString &objectName, const QString &tip) {
        auto *button = new QPushButton(parent);
        button->setObjectName(objectName);
        button->setProperty("iconOnly", true);
        button->setFixedSize(24, 22);
        Icons::setButtonIcon(button, QStringLiteral("rotate-ccw"), 13, false);
        button->setToolTip(tip);
        button->setAccessibleName(tip);
        button->setCursor(Qt::PointingHandCursor);
        return button;
    };
    const auto wireParamSlider = [this](ParamSlider *slider, QDoubleSpinBox *box, const QString &kind) {
        if (!slider || !box) {
            return;
        }
        slider->configure(box->minimum(), box->maximum(), box->singleStep());
        slider->setDoubleValue(box->value());
        connect(slider, &ParamSlider::doubleValueChanged, this, [this, box, kind](double value) {
            if (!box) {
                return;
            }
            const QSignalBlocker blocker(box);
            box->setValue(value);
            scheduleInspectorCommit(kind);
        });
        connect(slider, &ParamSlider::doubleClicked, this, [this, slider, box, kind] {
            if (!box || !slider->isEnabled()) {
                return;
            }
            NumericEntryDialog dialog(QStringLiteral("Enter Value"), box->toolTip(),
                                      slider->doubleValue(), slider->minimum(), slider->maximum(),
                                      slider->step(), box->decimals(), this);
            if (dialog.exec() != QDialog::Accepted) {
                return;
            }
            const double value = dialog.value();
            {
                const QSignalBlocker blocker(box);
                box->setValue(value);
            }
            slider->setDoubleValue(box->value());
            scheduleInspectorCommit(kind);
        });
        connect(box, QOverload<double>::of(&QDoubleSpinBox::valueChanged), this,
                [this, slider, kind](double value) {
                    if (slider) {
                        slider->setDoubleValue(value);
                    }
                    scheduleInspectorCommit(kind);
                });
    };

    // Clip tab: playback speed of the selected clip (MLT timewarp producer).
    // The Speed and Speed Ramp sections collapse from their headers, and the
    // collapsed state is remembered per clip type (video, audio, generator).
    m_clipHost = new QWidget(m_inspectorTabs);
    auto *clipLayout = new QVBoxLayout(m_clipHost);
    stylePanelLayout(clipLayout);
    clipLayout->setSpacing(6);
    m_clipSpeedTarget = new QLabel(QStringLiteral("Select a clip on the timeline"), m_clipHost);
    m_clipSpeedTarget->setObjectName(QStringLiteral("clipSpeedTarget"));
    m_clipSpeedTarget->setWordWrap(true);
    clipLayout->addWidget(m_clipSpeedTarget);
    const auto makeSectionToggle = [this](const QString &objectName, const QString &title) {
        auto *toggle = new QToolButton(m_clipHost);
        toggle->setObjectName(objectName);
        toggle->setText(title);
        toggle->setCheckable(true);
        toggle->setChecked(true);
        toggle->setToolButtonStyle(Qt::ToolButtonTextOnly);
        toggle->setArrowType(Qt::DownArrow);
        toggle->setAutoRaise(true);
        toggle->setCursor(Qt::PointingHandCursor);
        toggle->setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Fixed);
        toggle->setToolTip(QStringLiteral("Show or hide the %1 section; the choice is remembered per clip type").arg(title));
        return toggle;
    };

    m_clipSpeedToggle = makeSectionToggle(QStringLiteral("clipSpeedToggle"), QStringLiteral("CLIP SPEED"));
    clipLayout->addWidget(m_clipSpeedToggle);
    m_clipSpeedSection = new QWidget(m_clipHost);
    m_clipSpeedSection->setObjectName(QStringLiteral("clipSpeedSection"));
    auto *speedSectionLayout = new QVBoxLayout(m_clipSpeedSection);
    speedSectionLayout->setContentsMargins(0, 0, 0, 0);
    speedSectionLayout->setSpacing(6);
    auto *speedRow = new QHBoxLayout();
    speedRow->setSpacing(6);
    auto *speedLabel = new QLabel(QStringLiteral("Speed"), m_clipSpeedSection);
    m_clipSpeed = new QDoubleSpinBox(m_clipSpeedSection);
    m_clipSpeed->setObjectName(QStringLiteral("clipSpeedSpin"));
    m_clipSpeed->setRange(0.01, 20.0);
    m_clipSpeed->setDecimals(2);
    m_clipSpeed->setSingleStep(0.25);
    m_clipSpeed->setSuffix(QStringLiteral("x"));
    m_clipSpeed->setToolTip(QStringLiteral("Playback speed (0.01x .. 20x). Duration and source in-point rescale so the same source content stays in the clip."));
    m_clipSpeed->setKeyboardTracking(false);
    m_clipSpeedApply = new QPushButton(QStringLiteral("Apply"), m_clipSpeedSection);
    Icons::setButtonIcon(m_clipSpeedApply, QStringLiteral("check"), 14);
    m_clipSpeedApply->setObjectName(QStringLiteral("clipSpeedApply"));
    m_clipSpeedApply->setToolTip(QStringLiteral("Commit the speed change as an undoable edit"));
    speedRow->addWidget(speedLabel);
    speedRow->addWidget(m_clipSpeed, 1);
    speedRow->addWidget(m_clipSpeedApply);
    speedSectionLayout->addLayout(speedRow);
    auto *speedSliderRow = new QHBoxLayout();
    speedSliderRow->setSpacing(6);
    m_clipSpeedSlider = new ParamSlider(m_clipSpeedSection);
    m_clipSpeedSlider->setObjectName(QStringLiteral("clipSpeedSlider"));
    m_clipSpeedReset = makeRowReset(m_clipSpeedSection, QStringLiteral("clipSpeedReset"),
                                    QStringLiteral("Reset speed to 1.00x"));
    speedSliderRow->addWidget(m_clipSpeedSlider, 1);
    speedSliderRow->addWidget(m_clipSpeedReset);
    speedSectionLayout->addLayout(speedSliderRow);
    m_clipSpeedInfo = new QLabel(QStringLiteral("0.5x = slow motion, 1x = normal, 2x = double speed"), m_clipSpeedSection);
    m_clipSpeedInfo->setObjectName(QStringLiteral("clipSpeedInfo"));
    m_clipSpeedInfo->setWordWrap(true);
    speedSectionLayout->addWidget(m_clipSpeedInfo);
    clipLayout->addWidget(m_clipSpeedSection);

    m_clipRampToggle = makeSectionToggle(QStringLiteral("clipRampToggle"), QStringLiteral("SPEED RAMP"));
    clipLayout->addWidget(m_clipRampToggle);
    m_clipRampSection = new QWidget(m_clipHost);
    m_clipRampSection->setObjectName(QStringLiteral("clipRampSection"));
    auto *rampSectionLayout = new QVBoxLayout(m_clipRampSection);
    rampSectionLayout->setContentsMargins(0, 0, 0, 0);
    rampSectionLayout->setSpacing(6);
    auto *rampRow = new QHBoxLayout();
    rampRow->setSpacing(6);
    m_clipRamp = new QLineEdit(m_clipRampSection);
    m_clipRamp->setObjectName(QStringLiteral("clipRampEdit"));
    m_clipRamp->setPlaceholderText(QStringLiteral("0:0.5, 0.5:2"));
    m_clipRamp->setToolTip(QStringLiteral("Stepped speed ramp: at:speed points as fractions of the clip's source content (first at 0, e.g. 0:0.5, 0.5:2). The clip is split into gapless constant-speed segments."));
    m_clipRampApply = new QPushButton(QStringLiteral("Apply Ramp"), m_clipRampSection);
    Icons::setButtonIcon(m_clipRampApply, QStringLiteral("check"), 14);
    m_clipRampApply->setObjectName(QStringLiteral("clipRampApply"));
    m_clipRampApply->setToolTip(QStringLiteral("Commit the speed ramp as an undoable edit (one timewarp segment per point)"));
    rampRow->addWidget(m_clipRamp, 1);
    rampRow->addWidget(m_clipRampApply);
    rampSectionLayout->addLayout(rampRow);
    clipLayout->addWidget(m_clipRampSection);

    // Copy Attributes / Paste Attributes: move effects, grade, motion, LUT and
    // speed from one clip to another through a checklist.
    auto *attrRow = new QHBoxLayout();
    attrRow->setSpacing(6);
    m_btnCopyAttributes = new QPushButton(QStringLiteral("Copy Attributes"), m_clipHost);
    m_btnCopyAttributes->setObjectName(QStringLiteral("copyAttributesButton"));
    Icons::setButtonIcon(m_btnCopyAttributes, QStringLiteral("copy"), 14);
    m_btnCopyAttributes->setToolTip(QStringLiteral("Copy the selected clip's effects, colour grade, motion, LUT and speed"));
    m_btnPasteAttributes = new QPushButton(QStringLiteral("Paste Attributes..."), m_clipHost);
    m_btnPasteAttributes->setObjectName(QStringLiteral("pasteAttributesButton"));
    Icons::setButtonIcon(m_btnPasteAttributes, QStringLiteral("arrow-down-to-line"), 14);
    m_btnPasteAttributes->setToolTip(QStringLiteral("Paste chosen attributes from the copied clip onto the selected clip"));
    attrRow->addWidget(m_btnCopyAttributes);
    attrRow->addWidget(m_btnPasteAttributes);
    clipLayout->addLayout(attrRow);
    clipLayout->addStretch(1);

    wireParamSlider(m_clipSpeedSlider, m_clipSpeed, QStringLiteral("speed"));
    connect(m_clipSpeedToggle, &QToolButton::toggled, this, [this](bool expanded) {
        setClipSectionCollapsed(QStringLiteral("speed"), !expanded);
    });
    connect(m_clipRampToggle, &QToolButton::toggled, this, [this](bool expanded) {
        setClipSectionCollapsed(QStringLiteral("ramp"), !expanded);
    });
    connect(m_clipSpeedReset, &QPushButton::clicked, this,
            [this] { resetInspectorParam(QStringLiteral("speed")); });
    connect(m_clipSpeedApply, &QPushButton::clicked, this, [this] {
        if (m_selectedClip.isEmpty() || !m_clipSpeed) {
            return;
        }
        applySetClipSpeed(m_selectedTrack, m_selectedClip, m_clipSpeed->value());
    });
    connect(m_clipRampApply, &QPushButton::clicked, this, [this] {
        if (m_selectedClip.isEmpty() || !m_clipRamp) {
            return;
        }
        applySetClipSpeedRamp(m_selectedTrack, m_selectedClip, m_clipRamp->text());
    });
    connect(m_clipSpeed, QOverload<double>::of(&QDoubleSpinBox::valueChanged), this,
            [this](double) { updateClipSpeedInfo(); });
    connect(m_btnCopyAttributes, &QPushButton::clicked, this, [this] {
        QString copyError;
        if (copySelectedClipAttributes(&copyError)) {
            statusBar()->showMessage(
                QStringLiteral("Copied attributes from %1").arg(m_copiedAttributes.value(QStringLiteral("source")).toString()),
                4000);
            refreshClipSpeed();
        } else {
            statusBar()->showMessage(QStringLiteral("Nothing to copy: %1").arg(copyError), 4000);
        }
    });
    connect(m_btnPasteAttributes, &QPushButton::clicked, this, [this] {
        if (m_selectedClip.isEmpty()) {
            statusBar()->showMessage(QStringLiteral("Select a clip to paste attributes onto"), 4000);
            return;
        }
        if (m_copiedAttributes.isEmpty()) {
            statusBar()->showMessage(QStringLiteral("Copy attributes from a clip first"), 4000);
            return;
        }
        PasteAttributesDialog dialog(m_copiedAttributes.value(QStringLiteral("source")).toString(),
                                     m_copiedAttributes, this);
        if (dialog.exec() != QDialog::Accepted) {
            return;
        }
        QString pasteError;
        if (pasteClipAttributesToSelected(dialog.options(), &pasteError)) {
            statusBar()->showMessage(QStringLiteral("Pasted attributes onto %1").arg(m_selectedClip), 4000);
        } else {
            statusBar()->showMessage(QStringLiteral("Paste rejected: %1").arg(pasteError), 8000);
        }
    });
    addInspectorTab(m_clipHost, QStringLiteral("Clip"));

    // Inspector debounce: a slider drag commits once the user pauses, while a
    // faster live preview shows the pending look on the viewer in the meantime.
    m_inspectorDebounce = new QTimer(this);
    m_inspectorDebounce->setSingleShot(true);
    m_inspectorDebounce->setInterval(350);
    connect(m_inspectorDebounce, &QTimer::timeout, this, [this] { flushInspectorDebounce(); });
    m_livePreviewTimer = new QTimer(this);
    m_livePreviewTimer->setSingleShot(true);
    m_livePreviewTimer->setInterval(160);
    connect(m_livePreviewTimer, &QTimer::timeout, this, [this] { renderLiveInspectorPreview(); });

    // Transitions tab (user compositions between tracks).
    auto *transitionsHost = new QWidget(m_inspectorTabs);
    auto *transitionsLayout = new QVBoxLayout(transitionsHost);
    stylePanelLayout(transitionsLayout);
    transitionsLayout->setSpacing(8);
    m_transitionsList = new QListWidget(transitionsHost);
    m_transitionsList->setObjectName(QStringLiteral("transitionsList"));
    m_transitionsList->setToolTip(QStringLiteral("Double-click a transition to edit it"));
    transitionsLayout->addWidget(m_transitionsList, 1);
    m_transitionsEmpty = new QWidget(transitionsHost);
    m_transitionsEmpty->setObjectName(QStringLiteral("transitionsEmpty"));
    auto *transitionsEmptyLayout = new QVBoxLayout(m_transitionsEmpty);
    transitionsEmptyLayout->setContentsMargins(8, 16, 8, 16);
    transitionsEmptyLayout->setSpacing(8);
    transitionsEmptyLayout->addStretch(1);
    auto *transitionsEmptyLabel = new QLabel(
        QStringLiteral("No transitions between tracks yet"), m_transitionsEmpty);
    transitionsEmptyLabel->setObjectName(QStringLiteral("hintLabel"));
    transitionsEmptyLabel->setWordWrap(true);
    transitionsEmptyLabel->setAlignment(Qt::AlignCenter);
    transitionsEmptyLayout->addWidget(transitionsEmptyLabel);
    auto *transitionsEmptyAdd = new QPushButton(QStringLiteral("Add Transition"), m_transitionsEmpty);
    transitionsEmptyAdd->setObjectName(QStringLiteral("transitionsEmptyAdd"));
    Icons::setButtonIcon(transitionsEmptyAdd, QStringLiteral("plus"), 14);
    connect(transitionsEmptyAdd, &QPushButton::clicked, this, &MainWindow::addTransition);
    transitionsEmptyLayout->addWidget(transitionsEmptyAdd, 0, Qt::AlignHCenter);
    transitionsEmptyLayout->addStretch(1);
    m_transitionsEmpty->hide();
    transitionsLayout->addWidget(m_transitionsEmpty, 1);
    auto *transitionButtons = new QHBoxLayout();
    transitionButtons->setSpacing(6);
    auto *btnAddTransition = new QPushButton(QStringLiteral("Add..."), transitionsHost);
    auto *btnEditTransition = new QPushButton(QStringLiteral("Edit..."), transitionsHost);
    auto *btnRemoveTransition = new QPushButton(QStringLiteral("Remove"), transitionsHost);
    Icons::setButtonIcon(btnAddTransition, QStringLiteral("plus"), 14);
    Icons::setButtonIcon(btnEditTransition, QStringLiteral("pencil"), 14);
    Icons::setButtonIcon(btnRemoveTransition, QStringLiteral("trash-2"), 14);
    transitionButtons->addWidget(btnAddTransition);
    transitionButtons->addWidget(btnEditTransition);
    transitionButtons->addWidget(btnRemoveTransition);
    transitionsLayout->addLayout(transitionButtons);
    addInspectorTab(transitionsHost, QStringLiteral("Transitions"));

    // Mixer tab (audio track fader, pan and mute; backed by Kdenlive's
    // internal volume/panner filters on each audio track tractor).
    m_mixerHost = new QWidget(m_inspectorTabs);
    auto *mixerLayout = new QVBoxLayout(m_mixerHost);
    stylePanelLayout(mixerLayout);
    mixerLayout->setSpacing(6);
    auto *mixerLabel = new QLabel(QStringLiteral("AUDIO MIXER"), m_mixerHost);
    mixerLabel->setObjectName(QStringLiteral("sectionLabel"));
    mixerLayout->addWidget(mixerLabel);
    auto *mixerHint = new QLabel(
        QStringLiteral("Fader in dB (0 = unity) and pan (-1 left .. +1 right) per audio track"),
        m_mixerHost);
    mixerHint->setObjectName(QStringLiteral("hintLabel"));
    mixerHint->setWordWrap(true);
    mixerLayout->addWidget(mixerHint);
    auto *mixerRowsHost = new QWidget(m_mixerHost);
    m_mixerRows = new QVBoxLayout(mixerRowsHost);
    m_mixerRows->setContentsMargins(0, 0, 0, 0);
    m_mixerRows->setSpacing(6);
    mixerLayout->addWidget(mixerRowsHost, 1);
    addInspectorTab(m_mixerHost, QStringLiteral("Mixer"));

    // Scopes tab: colour scopes measured from one rendered project frame.
    m_scopeHost = new QWidget(m_inspectorTabs);
    auto *scopeLayout = new QVBoxLayout(m_scopeHost);
    stylePanelLayout(scopeLayout);
    scopeLayout->setSpacing(6);
    auto *scopeLabel = new QLabel(QStringLiteral("COLOUR SCOPES"), m_scopeHost);
    scopeLabel->setObjectName(QStringLiteral("sectionLabel"));
    scopeLayout->addWidget(scopeLabel);
    m_scopeInfo = new QLabel(QStringLiteral("Refresh to measure the frame at the playhead"), m_scopeHost);
    m_scopeInfo->setObjectName(QStringLiteral("scopeInfo"));
    m_scopeInfo->setWordWrap(true);
    scopeLayout->addWidget(m_scopeInfo);
    m_scopeWidget = new ScopeWidget(m_scopeHost);
    scopeLayout->addWidget(m_scopeWidget, 1);
    m_scopeRefresh = new QPushButton(QStringLiteral("Refresh at Playhead"), m_scopeHost);
    Icons::setButtonIcon(m_scopeRefresh, QStringLiteral("refresh-cw"), 14);
    m_scopeRefresh->setObjectName(QStringLiteral("scopeRefresh"));
    m_scopeRefresh->setToolTip(QStringLiteral("Render the current playhead frame and measure histogram, waveform and vectorscope"));
    scopeLayout->addWidget(m_scopeRefresh);
    connect(m_scopeRefresh, &QPushButton::clicked, this, &MainWindow::refreshScopes);
    addInspectorTab(m_scopeHost, QStringLiteral("Scopes"));

    // Colour tab: lift/gamma/gain grading on the selected video clip.
    m_colorHost = new QWidget(m_inspectorTabs);
    auto *colorLayout = new QVBoxLayout(m_colorHost);
    stylePanelLayout(colorLayout);
    colorLayout->setSpacing(6);
    auto *colorLabel = new QLabel(QStringLiteral("COLOUR GRADE"), m_colorHost);
    colorLabel->setObjectName(QStringLiteral("sectionLabel"));
    colorLayout->addWidget(colorLabel);
    m_colorInfo = new QLabel(QStringLiteral("Select a video clip to grade"), m_colorHost);
    m_colorInfo->setObjectName(QStringLiteral("colorInfo"));
    m_colorInfo->setWordWrap(true);
    colorLayout->addWidget(m_colorInfo);
    m_colorPreset = new QComboBox(m_colorHost);
    m_colorPreset->setObjectName(QStringLiteral("colorPreset"));
    for (const ColorPresetDef &preset : kColorPresets) {
        m_colorPreset->addItem(QString::fromLatin1(preset.label), QString::fromLatin1(preset.name));
    }
    m_colorPreset->addItem(QStringLiteral("Custom"), QStringLiteral("custom"));
    m_colorPreset->setToolTip(QStringLiteral("Grading preset; choose one then Apply, or fine-tune the channels"));
    colorLayout->addWidget(m_colorPreset);
    const QString channelNames[3] = {QStringLiteral("R"), QStringLiteral("G"), QStringLiteral("B")};
    const auto addGradeRow = [&](const QString &title, QDoubleSpinBox **boxes, ParamSlider **sliders,
                                 QPushButton **rowReset, double min, double max, double step,
                                 const QString &objectPrefix) {
        auto *header = new QHBoxLayout();
        header->setSpacing(4);
        auto *name = new QLabel(title, m_colorHost);
        name->setMinimumWidth(46);
        header->addWidget(name);
        header->addStretch(1);
        *rowReset = makeRowReset(m_colorHost, objectPrefix + QStringLiteral("Reset"),
                                 QStringLiteral("Reset %1 to its neutral value").arg(title));
        header->addWidget(*rowReset);
        colorLayout->addLayout(header);
        for (int c = 0; c < 3; ++c) {
            auto *row = new QHBoxLayout();
            row->setSpacing(4);
            auto *channel = new QLabel(channelNames[c], m_colorHost);
            channel->setFixedWidth(12);
            row->addWidget(channel);
            boxes[c] = new QDoubleSpinBox(m_colorHost);
            boxes[c]->setObjectName(objectPrefix + channelNames[c]);
            boxes[c]->setRange(min, max);
            boxes[c]->setDecimals(2);
            boxes[c]->setSingleStep(step);
            boxes[c]->setFixedWidth(68);
            boxes[c]->setToolTip(QStringLiteral("%1 %2 (%3..%4)").arg(title, channelNames[c])
                                     .arg(min).arg(max));
            row->addWidget(boxes[c]);
            sliders[c] = new ParamSlider(m_colorHost);
            sliders[c]->setObjectName(objectPrefix + channelNames[c] + QStringLiteral("Slider"));
            sliders[c]->setToolTip(QStringLiteral("%1 %2: drag to adjust (Shift fine, Ctrl coarse); double-click for numeric entry")
                                       .arg(title, channelNames[c]));
            wireParamSlider(sliders[c], boxes[c], QStringLiteral("grade"));
            row->addWidget(sliders[c], 1);
            colorLayout->addLayout(row);
        }
    };
    addGradeRow(QStringLiteral("Lift"), m_colorLift, m_colorLiftSlider, &m_colorLiftRowReset,
                -1.0, 1.0, 0.01, QStringLiteral("colorLift"));
    addGradeRow(QStringLiteral("Gamma"), m_colorGamma, m_colorGammaSlider, &m_colorGammaRowReset,
                0.1, 5.0, 0.01, QStringLiteral("colorGamma"));
    addGradeRow(QStringLiteral("Gain"), m_colorGain, m_colorGainSlider, &m_colorGainRowReset,
                0.0, 5.0, 0.01, QStringLiteral("colorGain"));
    m_colorApply = new QPushButton(QStringLiteral("Apply Grade"), m_colorHost);
    m_colorApply->setObjectName(QStringLiteral("colorApply"));
    Icons::setButtonIcon(m_colorApply, QStringLiteral("palette"), 14);
    m_colorReset = new QPushButton(QStringLiteral("Reset to Neutral"), m_colorHost);
    m_colorReset->setObjectName(QStringLiteral("colorReset"));
    Icons::setButtonIcon(m_colorReset, QStringLiteral("rotate-ccw"), 14);
    auto *colorButtons = new QHBoxLayout();
    colorButtons->setSpacing(6);
    colorButtons->addWidget(m_colorApply);
    colorButtons->addWidget(m_colorReset);
    colorLayout->addLayout(colorButtons);
    auto *lutLabel = new QLabel(QStringLiteral("3D LUT"), m_colorHost);
    lutLabel->setObjectName(QStringLiteral("sectionLabel"));
    colorLayout->addWidget(lutLabel);
    m_lutInfo = new QLabel(QStringLiteral("No LUT"), m_colorHost);
    m_lutInfo->setObjectName(QStringLiteral("lutInfo"));
    m_lutInfo->setWordWrap(true);
    colorLayout->addWidget(m_lutInfo);
    auto *lutRow = new QHBoxLayout();
    lutRow->setSpacing(4);
    m_lutPath = new QLineEdit(m_colorHost);
    m_lutPath->setObjectName(QStringLiteral("lutPath"));
    m_lutPath->setPlaceholderText(QStringLiteral("Path to a .cube, .3dl, .dat or .m3d file"));
    m_lutPath->setToolTip(QStringLiteral("3D LUT file applied by the FFmpeg lut3d filter"));
    lutRow->addWidget(m_lutPath, 1);
    m_lutBrowse = new QPushButton(QStringLiteral("Browse..."), m_colorHost);
    m_lutBrowse->setObjectName(QStringLiteral("lutBrowse"));
    Icons::setButtonIcon(m_lutBrowse, QStringLiteral("folder-open"), 14);
    lutRow->addWidget(m_lutBrowse);
    colorLayout->addLayout(lutRow);
    m_lutApply = new QPushButton(QStringLiteral("Apply LUT"), m_colorHost);
    m_lutApply->setObjectName(QStringLiteral("lutApply"));
    Icons::setButtonIcon(m_lutApply, QStringLiteral("check"), 14);
    m_lutClear = new QPushButton(QStringLiteral("Clear LUT"), m_colorHost);
    m_lutClear->setObjectName(QStringLiteral("lutClear"));
    Icons::setButtonIcon(m_lutClear, QStringLiteral("x"), 14);
    auto *lutButtons = new QHBoxLayout();
    lutButtons->setSpacing(6);
    lutButtons->addWidget(m_lutApply);
    lutButtons->addWidget(m_lutClear);
    colorLayout->addLayout(lutButtons);
    colorLayout->addStretch(1);
    connect(m_lutBrowse, &QPushButton::clicked, this, [this] {
        const QString path = QFileDialog::getOpenFileName(
            this, QStringLiteral("Choose a 3D LUT"), importDir(QStringLiteral("lut")),
            QStringLiteral("3D LUT files (*.cube *.3dl *.dat *.m3d);;All files (*)"));
        if (!path.isEmpty()) {
            rememberImportDir(QStringLiteral("lut"), path);
            if (m_lutPath) {
                m_lutPath->setText(path);
            }
        }
    });
    connect(m_lutApply, &QPushButton::clicked, this, [this] {
        if (!m_selectedClip.isEmpty() && m_lutPath) {
            const QString path = m_lutPath->text().trimmed();
            if (path.isEmpty()) {
                statusBar()->showMessage(QStringLiteral("Choose a LUT file first"), 4000);
                return;
            }
            applySetClipLut(m_selectedTrack, m_selectedClip, path);
        }
    });
    connect(m_lutClear, &QPushButton::clicked, this, [this] {
        if (!m_selectedClip.isEmpty()) {
            applySetClipLut(m_selectedTrack, m_selectedClip, QString());
        }
    });
    connect(m_colorPreset, QOverload<int>::of(&QComboBox::currentIndexChanged),
            this, &MainWindow::applyColorGradePreset);
    connect(m_colorApply, &QPushButton::clicked, this, [this] {
        if (!m_selectedClip.isEmpty()) {
            applySetClipGrade(m_selectedTrack, m_selectedClip, colorGradeFromControls());
        }
    });
    // Reset Section: neutral grade in one edit. Per-row and per-channel
    // resets live in the row headers and next to each channel.
    connect(m_colorReset, &QPushButton::clicked, this,
            [this] { resetInspectorParam(QStringLiteral("grade")); });
    connect(m_colorLiftRowReset, &QPushButton::clicked, this,
            [this] { resetInspectorParam(QStringLiteral("lift")); });
    connect(m_colorGammaRowReset, &QPushButton::clicked, this,
            [this] { resetInspectorParam(QStringLiteral("gamma")); });
    connect(m_colorGainRowReset, &QPushButton::clicked, this,
            [this] { resetInspectorParam(QStringLiteral("gain")); });
    // Hovering a preset in the open popup previews it on the viewer.
    if (m_colorPreset->view() && m_colorPreset->view()->viewport()) {
        m_colorPresetViewport = m_colorPreset->view()->viewport();
        m_colorPresetViewport->installEventFilter(this);
        m_colorPreset->view()->viewport()->setMouseTracking(true);
    }
    addInspectorTab(m_colorHost, QStringLiteral("Colour"));

    // Motion tab: zoom and reposition the selected video clip.
    m_motionHost = new QWidget(m_inspectorTabs);
    auto *motionLayout = new QVBoxLayout(m_motionHost);
    stylePanelLayout(motionLayout);
    motionLayout->setSpacing(6);
    auto *motionLabel = new QLabel(QStringLiteral("MOTION"), m_motionHost);
    motionLabel->setObjectName(QStringLiteral("sectionLabel"));
    motionLayout->addWidget(motionLabel);
    m_motionInfo = new QLabel(QStringLiteral("Select a video clip to move"), m_motionHost);
    m_motionInfo->setObjectName(QStringLiteral("motionInfo"));
    m_motionInfo->setWordWrap(true);
    motionLayout->addWidget(m_motionInfo);
    m_motionPreset = new QComboBox(m_motionHost);
    m_motionPreset->setObjectName(QStringLiteral("motionPreset"));
    for (const MotionPresetDef &preset : kMotionPresets) {
        m_motionPreset->addItem(QString::fromLatin1(preset.label), QString::fromLatin1(preset.name));
    }
    m_motionPreset->addItem(QStringLiteral("Custom"), QStringLiteral("custom"));
    m_motionPreset->setToolTip(QStringLiteral("Motion preset; choose one to apply, or fine-tune zoom and centre"));
    motionLayout->addWidget(m_motionPreset);
    const auto addMotionRow = [&](const QString &title, QDoubleSpinBox **box, ParamSlider **slider,
                                  QPushButton **reset, double min, double max, double step,
                                  const QString &objectName, const QString &tip) {
        auto *row = new QHBoxLayout();
        row->setSpacing(4);
        auto *name = new QLabel(title, m_motionHost);
        name->setFixedWidth(70);
        row->addWidget(name);
        *box = new QDoubleSpinBox(m_motionHost);
        (*box)->setObjectName(objectName);
        (*box)->setRange(min, max);
        (*box)->setDecimals(2);
        (*box)->setSingleStep(step);
        (*box)->setToolTip(tip);
        (*box)->setFixedWidth(72);
        row->addWidget(*box);
        *slider = new ParamSlider(m_motionHost);
        (*slider)->setObjectName(objectName + QStringLiteral("Slider"));
        (*slider)->setToolTip(QStringLiteral("%1: drag to adjust (Shift fine, Ctrl coarse); double-click for numeric entry").arg(title));
        wireParamSlider(*slider, *box, QStringLiteral("motion"));
        row->addWidget(*slider, 1);
        *reset = makeRowReset(m_motionHost, objectName + QStringLiteral("Reset"),
                              QStringLiteral("Reset %1 to its default").arg(title));
        row->addWidget(*reset);
        motionLayout->addLayout(row);
    };
    addMotionRow(QStringLiteral("Zoom"), &m_motionZoom, &m_motionZoomSlider, &m_motionZoomReset,
                 0.05, 10.0, 0.05, QStringLiteral("motionZoom"),
                 QStringLiteral("Zoom factor: 1.00 fits the frame, 2.00 is 2x punch-in"));
    addMotionRow(QStringLiteral("Centre X"), &m_motionCenterX, &m_motionCenterXSlider,
                 &m_motionCenterXReset, 0.0, 1.0, 0.01, QStringLiteral("motionCenterX"),
                 QStringLiteral("Where the scaled picture's centre lands across the frame (0.5 is centred)"));
    addMotionRow(QStringLiteral("Centre Y"), &m_motionCenterY, &m_motionCenterYSlider,
                 &m_motionCenterYReset, 0.0, 1.0, 0.01, QStringLiteral("motionCenterY"),
                 QStringLiteral("Where the scaled picture's centre lands down the frame (0.5 is centred)"));
    m_motionApply = new QPushButton(QStringLiteral("Apply Motion"), m_motionHost);
    m_motionApply->setObjectName(QStringLiteral("motionApply"));
    Icons::setButtonIcon(m_motionApply, QStringLiteral("check"), 14);
    m_motionReset = new QPushButton(QStringLiteral("Reset to Fit"), m_motionHost);
    m_motionReset->setObjectName(QStringLiteral("motionReset"));
    Icons::setButtonIcon(m_motionReset, QStringLiteral("rotate-ccw"), 14);
    auto *motionButtons = new QHBoxLayout();
    motionButtons->setSpacing(6);
    motionButtons->addWidget(m_motionApply);
    motionButtons->addWidget(m_motionReset);
    motionLayout->addLayout(motionButtons);
    motionLayout->addStretch(1);
    connect(m_motionPreset, QOverload<int>::of(&QComboBox::currentIndexChanged),
            this, &MainWindow::applyMotionPreset);
    connect(m_motionApply, &QPushButton::clicked, this, [this] {
        if (!m_selectedClip.isEmpty()) {
            applySetClipMotion(m_selectedTrack, m_selectedClip, motionFromControls());
        }
    });
    // Reset Section: fit to frame in one edit.
    connect(m_motionReset, &QPushButton::clicked, this,
            [this] { resetInspectorParam(QStringLiteral("motion")); });
    connect(m_motionZoomReset, &QPushButton::clicked, this,
            [this] { resetInspectorParam(QStringLiteral("zoom")); });
    connect(m_motionCenterXReset, &QPushButton::clicked, this,
            [this] { resetInspectorParam(QStringLiteral("center_x")); });
    connect(m_motionCenterYReset, &QPushButton::clicked, this,
            [this] { resetInspectorParam(QStringLiteral("center_y")); });
    // Hovering a preset in the open popup previews it on the viewer.
    if (m_motionPreset->view() && m_motionPreset->view()->viewport()) {
        m_motionPresetViewport = m_motionPreset->view()->viewport();
        m_motionPresetViewport->installEventFilter(this);
        m_motionPreset->view()->viewport()->setMouseTracking(true);
    }
    addInspectorTab(m_motionHost, QStringLiteral("Motion"));

    // Keyframes tab: graphical curve editor for the selected clip's animated
    // effect parameter (typed keyframes committed through `update_effect`).
    m_kfHost = new QWidget(m_inspectorTabs);
    auto *kfLayout = new QVBoxLayout(m_kfHost);
    stylePanelLayout(kfLayout);
    kfLayout->setSpacing(6);
    auto *kfLabel = new QLabel(QStringLiteral("KEYFRAMES"), m_kfHost);
    kfLabel->setObjectName(QStringLiteral("sectionLabel"));
    kfLayout->addWidget(kfLabel);
    m_kfInfo = new QLabel(QStringLiteral("Select a clip with an effect to animate"), m_kfHost);
    m_kfInfo->setObjectName(QStringLiteral("kfInfo"));
    m_kfInfo->setWordWrap(true);
    kfLayout->addWidget(m_kfInfo);
    m_kfEffectCombo = new QComboBox(m_kfHost);
    m_kfEffectCombo->setObjectName(QStringLiteral("kfEffectCombo"));
    m_kfEffectCombo->setToolTip(QStringLiteral("Effect and numeric parameter whose keyframe curve is shown"));
    kfLayout->addWidget(m_kfEffectCombo);
    m_kfGraph = new KeyframeGraph(m_kfHost);
    kfLayout->addWidget(m_kfGraph, 1);
    auto *kfInterpRow = new QHBoxLayout();
    kfInterpRow->setSpacing(4);
    kfInterpRow->addWidget(new QLabel(QStringLiteral("Interpolation"), m_kfHost));
    m_kfInterp = new QComboBox(m_kfHost);
    m_kfInterp->setObjectName(QStringLiteral("kfInterp"));
    m_kfInterp->setToolTip(QStringLiteral("Interpolation of the selected keyframe"));
    struct KeyframeInterpDef {
        const char *name;
        const char *label;
    };
    const KeyframeInterpDef kfInterps[] = {
        {"linear", "Linear"},
        {"discrete", "Hold (discrete)"},
        {"smooth", "Smooth"},
        {"smooth_natural", "Smooth (natural)"},
        {"smooth_tight", "Smooth (tight)"},
        {"sinusoidal_in_out", "Sinusoidal in/out"},
        {"quadratic_in_out", "Quadratic in/out"},
        {"cubic_in_out", "Cubic in/out"},
        {"back_in_out", "Back in/out"},
        {"elastic_in_out", "Elastic in/out"},
        {"bounce_in_out", "Bounce in/out"},
    };
    for (const KeyframeInterpDef &interp : kfInterps) {
        m_kfInterp->addItem(QString::fromLatin1(interp.label), QString::fromLatin1(interp.name));
    }
    kfInterpRow->addWidget(m_kfInterp, 1);
    kfLayout->addLayout(kfInterpRow);
    // Step between keyframes without reaching for the graph; the count label
    // shows how many points the curve holds and where the selection sits.
    auto *kfNavRow = new QHBoxLayout();
    kfNavRow->setSpacing(4);
    m_kfPrev = new QPushButton(m_kfHost);
    m_kfPrev->setObjectName(QStringLiteral("kfPrev"));
    m_kfPrev->setProperty("iconOnly", true);
    m_kfPrev->setFixedSize(28, 24);
    Icons::setButtonIcon(m_kfPrev, QStringLiteral("chevron-left"), 14, false);
    m_kfPrev->setToolTip(QStringLiteral("Select the previous keyframe (Left arrow in the graph)"));
    m_kfPrev->setAccessibleName(QStringLiteral("Previous keyframe"));
    m_kfNext = new QPushButton(m_kfHost);
    m_kfNext->setObjectName(QStringLiteral("kfNext"));
    m_kfNext->setProperty("iconOnly", true);
    m_kfNext->setFixedSize(28, 24);
    Icons::setButtonIcon(m_kfNext, QStringLiteral("chevron-right"), 14, false);
    m_kfNext->setToolTip(QStringLiteral("Select the next keyframe (Right arrow in the graph)"));
    m_kfNext->setAccessibleName(QStringLiteral("Next keyframe"));
    m_kfCount = new QLabel(QStringLiteral("0 keyframes"), m_kfHost);
    m_kfCount->setObjectName(QStringLiteral("kfCount"));
    m_kfCount->setAlignment(Qt::AlignCenter);
    m_kfPrev->setCursor(Qt::PointingHandCursor);
    m_kfNext->setCursor(Qt::PointingHandCursor);
    kfNavRow->addWidget(m_kfPrev);
    kfNavRow->addWidget(m_kfNext);
    kfNavRow->addWidget(m_kfCount, 1);
    kfLayout->addLayout(kfNavRow);
    m_kfRemove = new QPushButton(QStringLiteral("Delete Keyframe"), m_kfHost);
    m_kfRemove->setObjectName(QStringLiteral("kfRemove"));
    Icons::setButtonIcon(m_kfRemove, QStringLiteral("trash-2"), 14);
    m_kfApply = new QPushButton(QStringLiteral("Apply Keyframes"), m_kfHost);
    m_kfApply->setObjectName(QStringLiteral("kfApply"));
    Icons::setButtonIcon(m_kfApply, QStringLiteral("check"), 14);
    auto *kfButtons = new QHBoxLayout();
    kfButtons->setSpacing(6);
    kfButtons->addWidget(m_kfRemove);
    kfButtons->addWidget(m_kfApply);
    kfLayout->addLayout(kfButtons);
    connect(m_kfEffectCombo, QOverload<int>::of(&QComboBox::currentIndexChanged),
            this, [this](int) { loadKeyframeEffect(); });
    connect(m_kfGraph, &KeyframeGraph::selectionChanged, this, [this] { updateKeyframeInfo(); });
    connect(m_kfGraph, &KeyframeGraph::keyframesChanged, this, [this] { updateKeyframeInfo(); });
    connect(m_kfInterp, QOverload<int>::of(&QComboBox::currentIndexChanged), this, [this](int index) {
        if (index >= 0 && m_kfGraph) {
            m_kfGraph->setSelectedInterpolation(m_kfInterp->itemData(index).toString());
        }
    });
    connect(m_kfPrev, &QPushButton::clicked, this, [this] {
        if (m_kfGraph) {
            m_kfGraph->selectPrevious();
        }
    });
    connect(m_kfNext, &QPushButton::clicked, this, [this] {
        if (m_kfGraph) {
            m_kfGraph->selectNext();
        }
    });
    connect(m_kfRemove, &QPushButton::clicked, this, [this] {
        if (m_kfGraph) {
            m_kfGraph->removeSelected();
        }
    });
    connect(m_kfApply, &QPushButton::clicked, this, [this] { applyKeyframeEdits(); });
    addInspectorTab(m_kfHost, QStringLiteral("Keyframes"));

    // History tab.
    auto *historyHost = new QWidget(m_inspectorTabs);
    auto *historyLayout = new QVBoxLayout(historyHost);
    stylePanelLayout(historyLayout);
    m_historyList = new QListWidget(historyHost);
    m_historyList->setToolTip(QStringLiteral("Journal entries, newest last. Use Ctrl+Z / Ctrl+Shift+Z to step."));
    historyLayout->addWidget(m_historyList, 1);
    addInspectorTab(historyHost, QStringLiteral("History"));

    // Approvals tab (AI changes waiting for a human decision).
    auto *approvalsHost = new QWidget(m_inspectorTabs);
    auto *approvalsLayout = new QVBoxLayout(approvalsHost);
    stylePanelLayout(approvalsLayout);
    approvalsLayout->setSpacing(8);
    m_approvalsList = new QListWidget(approvalsHost);
    approvalsLayout->addWidget(m_approvalsList, 1);
    auto *approvalButtons = new QHBoxLayout();
    approvalButtons->setSpacing(6);
    QPushButton *btnApprove = new QPushButton(QStringLiteral("Approve"), approvalsHost);
    btnApprove->setObjectName(QStringLiteral("primaryButton"));
    Icons::setButtonIcon(btnApprove, QStringLiteral("check"), 14, true, QColor(QStringLiteral("#081018")));
    QPushButton *btnReject = new QPushButton(QStringLiteral("Reject"), approvalsHost);
    Icons::setButtonIcon(btnReject, QStringLiteral("x"), 14);
    approvalButtons->addWidget(btnApprove);
    approvalButtons->addWidget(btnReject);
    approvalsLayout->addLayout(approvalButtons);
    addInspectorTab(approvalsHost, QStringLiteral("Approvals"));

    // Snapshots tab: named versions + archived backups/autosaves.
    auto *snapshotsHost = new QWidget(m_inspectorTabs);
    auto *snapLayout = new QVBoxLayout(snapshotsHost);
    stylePanelLayout(snapLayout);
    snapLayout->setSpacing(6);
    auto *snapLabel = new QLabel(QStringLiteral("NAMED VERSIONS"), snapshotsHost);
    snapLabel->setObjectName(QStringLiteral("sectionLabel"));
    snapLayout->addWidget(snapLabel);
    m_snapshotName = new QLineEdit(snapshotsHost);
    m_snapshotName->setPlaceholderText(QStringLiteral("Snapshot name (e.g. rough-cut v2)"));
    m_snapshotName->setText(QStringLiteral("v1"));
    snapLayout->addWidget(m_snapshotName);
    m_snapshotNote = new QLineEdit(snapshotsHost);
    m_snapshotNote->setPlaceholderText(QStringLiteral("Optional note"));
    snapLayout->addWidget(m_snapshotNote);
    auto *snapButtons = new QHBoxLayout();
    snapButtons->setSpacing(6);
    auto *btnSaveSnap = new QPushButton(QStringLiteral("Save Snapshot"), snapshotsHost);
    btnSaveSnap->setObjectName(QStringLiteral("primaryButton"));
    Icons::setButtonIcon(btnSaveSnap, QStringLiteral("camera"), 14, true, QColor(QStringLiteral("#081018")));
    auto *btnRestoreSnap = new QPushButton(QStringLiteral("Restore as Copy"), snapshotsHost);
    Icons::setButtonIcon(btnRestoreSnap, QStringLiteral("history"), 14);
    btnRestoreSnap->setToolTip(QStringLiteral("Restore the selected snapshot as a new session copy; the current session is untouched"));
    snapButtons->addWidget(btnSaveSnap);
    snapButtons->addWidget(btnRestoreSnap);
    snapLayout->addLayout(snapButtons);
    m_snapshotsList = new QListWidget(snapshotsHost);
    m_snapshotsList->setMinimumHeight(110);
    snapLayout->addWidget(m_snapshotsList, 1);
    auto *backupLabel = new QLabel(QStringLiteral("ARCHIVED BACKUPS & AUTOSAVES"), snapshotsHost);
    backupLabel->setObjectName(QStringLiteral("sectionLabel"));
    snapLayout->addWidget(backupLabel);
    m_backupsList = new QListWidget(snapshotsHost);
    m_backupsList->setMaximumHeight(110);
    m_backupsList->setToolTip(QStringLiteral("Backups and archived autosaves kept in the session's backups folder"));
    snapLayout->addWidget(m_backupsList);
    auto *backupButtons = new QHBoxLayout();
    backupButtons->setSpacing(6);
    m_btnReopenBackup = new QPushButton(QStringLiteral("Reopen Archived Copy"), snapshotsHost);
    Icons::setButtonIcon(m_btnReopenBackup, QStringLiteral("archive-restore"), 14);
    m_btnReopenBackup->setToolTip(QStringLiteral("Reopen the selected archived backup or autosave as a new session copy; the current session is untouched"));
    m_btnReopenBackup->setEnabled(false);
    backupButtons->addWidget(m_btnReopenBackup);
    snapLayout->addLayout(backupButtons);
    m_backupNotice = new QLabel(snapshotsHost);
    m_backupNotice->setObjectName(QStringLiteral("hintLabel"));
    m_backupNotice->setWordWrap(true);
    m_backupNotice->setVisible(false);
    snapLayout->addWidget(m_backupNotice);
    addInspectorTab(snapshotsHost, QStringLiteral("Snapshots"));

    // Render Queue tab: persistent queue jobs + worker controls.
    auto *queueHost = new QWidget(m_inspectorTabs);
    auto *queueLayout = new QVBoxLayout(queueHost);
    stylePanelLayout(queueLayout);
    queueLayout->setSpacing(6);
    auto *queueLabel = new QLabel(QStringLiteral("RENDER QUEUE"), queueHost);
    queueLabel->setObjectName(QStringLiteral("sectionLabel"));
    queueLayout->addWidget(queueLabel);
    m_queueCounts = new QLabel(QStringLiteral("Queue empty"), queueHost);
    m_queueCounts->setObjectName(QStringLiteral("hintLabel"));
    queueLayout->addWidget(m_queueCounts);
    m_queueList = new QListWidget(queueHost);
    m_queueList->setToolTip(QStringLiteral("Queued and finished renders for this session"));
    queueLayout->addWidget(m_queueList, 1);
    m_queueEmpty = new QWidget(queueHost);
    m_queueEmpty->setObjectName(QStringLiteral("queueEmpty"));
    auto *queueEmptyLayout = new QVBoxLayout(m_queueEmpty);
    queueEmptyLayout->setContentsMargins(8, 12, 8, 12);
    queueEmptyLayout->setSpacing(8);
    queueEmptyLayout->addStretch(1);
    auto *queueEmptyLabel = new QLabel(QStringLiteral("No renders queued yet"), m_queueEmpty);
    queueEmptyLabel->setObjectName(QStringLiteral("hintLabel"));
    queueEmptyLabel->setWordWrap(true);
    queueEmptyLabel->setAlignment(Qt::AlignCenter);
    queueEmptyLayout->addWidget(queueEmptyLabel);
    auto *queueEmptyRender = new QPushButton(QStringLiteral("New Render"), m_queueEmpty);
    queueEmptyRender->setObjectName(QStringLiteral("queueEmptyRender"));
    queueEmptyRender->setToolTip(QStringLiteral("Open the render dialog to queue an export"));
    Icons::setButtonIcon(queueEmptyRender, QStringLiteral("plus"), 14);
    connect(queueEmptyRender, &QPushButton::clicked, this, &MainWindow::renderRange);
    queueEmptyLayout->addWidget(queueEmptyRender, 0, Qt::AlignHCenter);
    queueEmptyLayout->addStretch(1);
    m_queueEmpty->hide();
    queueLayout->addWidget(m_queueEmpty, 1);
    auto *queueButtons = new QHBoxLayout();
    queueButtons->setSpacing(6);
    m_btnRunQueue = new QPushButton(QStringLiteral("Run Queue"), queueHost);
    m_btnRunQueue->setObjectName(QStringLiteral("primaryButton"));
    m_btnRunQueue->setToolTip(QStringLiteral("Render queued jobs in the background, one at a time"));
    Icons::setButtonIcon(m_btnRunQueue, QStringLiteral("play"), 14, true, QColor(QStringLiteral("#081018")));
    m_btnCancelQueue = new QPushButton(QStringLiteral("Cancel Job"), queueHost);
    Icons::setButtonIcon(m_btnCancelQueue, QStringLiteral("square"), 14);
    m_btnCancelQueue->setToolTip(QStringLiteral("Cancel the selected job while it is still waiting"));
    queueButtons->addWidget(m_btnRunQueue);
    queueButtons->addWidget(m_btnCancelQueue);
    queueLayout->addLayout(queueButtons);
    auto *queueOutputButtons = new QHBoxLayout();
    queueOutputButtons->setSpacing(6);
    m_btnOpenQueue = new QPushButton(QStringLiteral("Open Output"), queueHost);
    m_btnOpenQueue->setObjectName(QStringLiteral("queueOpenButton"));
    m_btnOpenQueue->setToolTip(QStringLiteral("Open the selected job's finished output (double-click a completed job)"));
    m_btnRevealQueue = new QPushButton(QStringLiteral("Reveal"), queueHost);
    m_btnRevealQueue->setObjectName(QStringLiteral("queueRevealButton"));
    m_btnRevealQueue->setToolTip(QStringLiteral("Show the selected job's output in Explorer"));
    m_btnCopyQueue = new QPushButton(QStringLiteral("Copy Path"), queueHost);
    m_btnCopyQueue->setObjectName(QStringLiteral("queueCopyPathButton"));
    m_btnCopyQueue->setToolTip(QStringLiteral("Copy the selected job's output path to the clipboard"));
    queueOutputButtons->addWidget(m_btnOpenQueue);
    queueOutputButtons->addWidget(m_btnRevealQueue);
    queueOutputButtons->addWidget(m_btnCopyQueue);
    queueLayout->addLayout(queueOutputButtons);
    auto *queueEditButtons = new QHBoxLayout();
    queueEditButtons->setSpacing(6);
    m_btnEditQueue = new QPushButton(QStringLiteral("Edit"), queueHost);
    m_btnEditQueue->setObjectName(QStringLiteral("queueEditButton"));
    m_btnEditQueue->setToolTip(QStringLiteral("Change the selected queued job's export settings"));
    m_btnDuplicateQueue = new QPushButton(QStringLiteral("Duplicate"), queueHost);
    m_btnDuplicateQueue->setObjectName(QStringLiteral("queueDuplicateButton"));
    m_btnDuplicateQueue->setToolTip(QStringLiteral("Add a copy of the selected queued job at the end of the queue"));
    m_btnQueueUp = new QPushButton(QStringLiteral("Up"), queueHost);
    m_btnQueueUp->setObjectName(QStringLiteral("queueUpButton"));
    m_btnQueueUp->setToolTip(QStringLiteral("Move the selected queued job earlier in the queue"));
    m_btnQueueDown = new QPushButton(QStringLiteral("Down"), queueHost);
    m_btnQueueDown->setObjectName(QStringLiteral("queueDownButton"));
    m_btnQueueDown->setToolTip(QStringLiteral("Move the selected queued job later in the queue"));
    queueEditButtons->addWidget(m_btnEditQueue);
    queueEditButtons->addWidget(m_btnDuplicateQueue);
    queueEditButtons->addWidget(m_btnQueueUp);
    queueEditButtons->addWidget(m_btnQueueDown);
    queueLayout->addLayout(queueEditButtons);
    addInspectorTab(queueHost, QStringLiteral("Render Queue"));

    inspectorDock->setWidget(m_inspectorTabs);
    auto *inspectorTitle = new QWidget(inspectorDock);
    inspectorTitle->setFixedHeight(0);
    inspectorDock->setTitleBarWidget(inspectorTitle);
    inspectorDock->setFeatures(QDockWidget::NoDockWidgetFeatures);
    addDockWidget(Qt::RightDockWidgetArea, inspectorDock);
    // Viewer header View menu: panel visibility toggles, like the reference.
    if (auto *viewMenuButton = findChild<QToolButton *>(QStringLiteral("viewerViewMenu"))) {
        auto *viewMenu = new QMenu(viewMenuButton);
        viewMenu->addAction(binDock->toggleViewAction());
        viewMenu->addAction(inspectorDock->toggleViewAction());
        viewMenu->addAction(timelineDock->toggleViewAction());
        viewMenu->addSeparator();
        m_actZoomFit = viewMenu->addAction(QStringLiteral("Zoom to Fit"));
        m_actZoomFit->setCheckable(true);
        m_actZoomFit->setShortcut(QKeySequence(QStringLiteral("Alt+0")));
        m_actZoomFit->setToolTip(QStringLiteral("Fit the whole frame in the viewer (Alt+0)"));
        m_actZoom100 = viewMenu->addAction(QStringLiteral("Zoom 100%"));
        m_actZoom100->setCheckable(true);
        m_actZoom100->setShortcut(QKeySequence(QStringLiteral("Alt+1")));
        m_actZoom100->setToolTip(QStringLiteral("Show one image pixel per screen pixel; drag to pan (Alt+1)"));
        m_actZoom200 = viewMenu->addAction(QStringLiteral("Zoom 200%"));
        m_actZoom200->setCheckable(true);
        m_actZoom200->setShortcut(QKeySequence(QStringLiteral("Alt+2")));
        m_actZoom200->setToolTip(QStringLiteral("Show the frame at double size; drag to pan (Alt+2)"));
        viewMenu->addSeparator();
        m_actSafeArea = viewMenu->addAction(QStringLiteral("Safe Areas"));
        m_actSafeArea->setCheckable(true);
        m_actSafeArea->setToolTip(QStringLiteral("Overlay action and title safe area guides on the viewer"));
        m_actCenterCross = viewMenu->addAction(QStringLiteral("Center Cross"));
        m_actCenterCross->setCheckable(true);
        m_actCenterCross->setToolTip(QStringLiteral("Overlay a centre cross on the viewer"));
        viewMenuButton->setMenu(viewMenu);
        connect(m_actZoomFit, &QAction::triggered, this, [this] { setViewerZoom(0); });
        connect(m_actZoom100, &QAction::triggered, this, [this] { setViewerZoom(1); });
        connect(m_actZoom200, &QAction::triggered, this, [this] { setViewerZoom(2); });
        connect(m_actSafeArea, &QAction::toggled, this, [this](bool visible) {
            if (m_preview) {
                m_preview->setSafeAreaVisible(visible);
            }
            if (m_sourcePreview) {
                m_sourcePreview->setSafeAreaVisible(visible);
            }
        });
        connect(m_actCenterCross, &QAction::toggled, this, [this](bool visible) {
            if (m_preview) {
                m_preview->setCenterCrossVisible(visible);
            }
            if (m_sourcePreview) {
                m_sourcePreview->setCenterCrossVisible(visible);
            }
        });
    }
    // Default dock height: give the timeline enough room for four tracks, the
    // zoom scrollbar and the transport strip without squeezing the bottom
    // track. Horizontal dock widths stay at their natural size hints.
    resizeDocks({timelineDock}, {356}, Qt::Vertical);
    connect(btnSaveSnap, &QPushButton::clicked, this, &MainWindow::createSnapshotInteractive);
    connect(btnRestoreSnap, &QPushButton::clicked, this, &MainWindow::restoreSnapshotInteractive);
    connect(m_btnRunQueue, &QPushButton::clicked, this, &MainWindow::runQueueInteractive);
    connect(m_btnCancelQueue, &QPushButton::clicked, this, &MainWindow::cancelSelectedQueueJob);
    connect(m_btnOpenQueue, &QPushButton::clicked, this, &MainWindow::openSelectedQueueOutput);
    connect(m_btnRevealQueue, &QPushButton::clicked, this, &MainWindow::revealSelectedQueueOutput);
    connect(m_btnCopyQueue, &QPushButton::clicked, this, &MainWindow::copySelectedQueueOutputPath);
    connect(m_btnDuplicateQueue, &QPushButton::clicked, this, &MainWindow::duplicateSelectedQueueJob);
    connect(m_btnEditQueue, &QPushButton::clicked, this, &MainWindow::editSelectedQueueJob);
    connect(m_btnQueueUp, &QPushButton::clicked, this, [this] { moveSelectedQueueJob(-1); });
    connect(m_btnQueueDown, &QPushButton::clicked, this, [this] { moveSelectedQueueJob(1); });
    connect(m_queueList, &QListWidget::itemDoubleClicked, this, [this](QListWidgetItem *item) {
        if (item) {
            m_queueList->setCurrentItem(item);
        }
        openSelectedQueueOutput();
    });
    connect(m_queueList, &QListWidget::currentItemChanged, this,
            [this](QListWidgetItem *, QListWidgetItem *) { updateQueueButtons(); });
    connect(m_snapshotsList, &QListWidget::itemDoubleClicked, this, [this](QListWidgetItem *) {
        restoreSnapshotInteractive();
    });
    connect(m_btnReopenBackup, &QPushButton::clicked, this, &MainWindow::restoreBackupInteractive);
    connect(m_backupsList, &QListWidget::itemDoubleClicked, this, [this](QListWidgetItem *) {
        restoreBackupInteractive();
    });
    connect(m_backupsList, &QListWidget::currentItemChanged, this, [this](QListWidgetItem *, QListWidgetItem *) {
        updateBackupButtons();
    });

    // Menus.
    auto *fileMenu = m_menuBar->addMenu(QStringLiteral("&File"));
    QAction *actOpen = fileMenu->addAction(QStringLiteral("&Open Project..."));
    actOpen->setShortcut(QKeySequence::Open);
    m_recentMenu = fileMenu->addMenu(QStringLiteral("Reopen &Recent"));
    m_recentMenu->setToolTip(QStringLiteral("Reopen one of the most recent sessions"));
    m_recentMenu->menuAction()->setToolTip(QStringLiteral("Reopen one of the most recent sessions"));
    connect(m_recentMenu, &QMenu::aboutToShow, this, &MainWindow::rebuildRecentMenu);
    QAction *actSave = fileMenu->addAction(QStringLiteral("Save Project &As..."));
    actSave->setShortcut(QKeySequence::SaveAs);
    QMenu *importMenu = fileMenu->addMenu(QStringLiteral("&Import"));
    importMenu->menuAction()->setToolTip(QStringLiteral("Bring media, edit lists or another project into this session"));
    QAction *actImportMedia = importMenu->addAction(QStringLiteral("Import &Media…"));
    actImportMedia->setShortcut(QKeySequence(QStringLiteral("Ctrl+I")));
    m_actImportFcpxml = importMenu->addAction(QStringLiteral("Import &FCPXML…"));
    m_actImportFcpxml->setToolTip(QStringLiteral("Import a Final Cut Pro XML (FCPXML) library document onto the timeline"));
    m_actImportEdl = importMenu->addAction(QStringLiteral("Import &EDL…"));
    m_actImportEdl->setToolTip(QStringLiteral("Import a CMX3600 EDL cut list onto the timeline"));
    importMenu->addSeparator();
    QAction *actRestoreArchive = importMenu->addAction(QStringLiteral("&Restore Project Archive…"));
    actRestoreArchive->setToolTip(QStringLiteral("Restore a portable .widearchive as a new self-contained session copy"));
    QMenu *exportMenu = fileMenu->addMenu(QStringLiteral("&Export"));
    exportMenu->menuAction()->setToolTip(QStringLiteral("Render or export the timeline and project"));
    m_actRender = exportMenu->addAction(QStringLiteral("&Render…"));
    m_actRender->setShortcut(QKeySequence(Qt::CTRL | Qt::Key_Return));
    exportMenu->addSeparator();
    m_actExportEdl = exportMenu->addAction(QStringLiteral("Export &EDL…"));
    m_actExportEdl->setToolTip(QStringLiteral("Export the timeline as a CMX3600 EDL cut list for other editors"));
    m_actExportFcpxml = exportMenu->addAction(QStringLiteral("Export FCP&XML…"));
    m_actExportFcpxml->setToolTip(QStringLiteral("Export the timeline as a Final Cut Pro XML (FCPXML) library for Final Cut Pro and DaVinci Resolve"));
    QAction *actExportArchive = exportMenu->addAction(QStringLiteral("Export Project &Archive…"));
    actExportArchive->setToolTip(QStringLiteral("Collect the session and its media into one portable .widearchive file for backup or moving"));
    m_actProxies = fileMenu->addAction(QStringLiteral("Generate &Proxies for Library"));
    m_actProxies->setToolTip(QStringLiteral("Build fast, low-resolution editing proxies for bin media (originals are never modified)"));
    fileMenu->addSeparator();
    m_actSettings = fileMenu->addAction(QStringLiteral("&Settings…"));
    m_actSettings->setShortcut(QKeySequence(QStringLiteral("Ctrl+,")));
    m_actSnapshot = fileMenu->addAction(QStringLiteral("Save S&napshot…"));
    m_actSnapshot->setShortcut(QKeySequence(QStringLiteral("Ctrl+Shift+V")));
    fileMenu->addSeparator();
    QMenu *projectTemplateMenu = fileMenu->addMenu(QStringLiteral("New Project from &Template"));
    projectTemplateMenu->setToolTip(QStringLiteral("Start a new empty session with a preset resolution, frame rate and track layout"));
    struct ShellProjectTemplate {
        const char *id;
        const char *label;
    };
    const ShellProjectTemplate shellProjectTemplates[] = {
        {"vertical-1080p30", "Vertical Social 1080p 30 fps"},
        {"vertical-1080p60", "Vertical Social 1080p 60 fps"},
        {"cinematic-4k24", "Cinematic 4K 24 fps"},
        {"youtube-4k60", "YouTube 4K 60 fps"},
        {"podcast-1080p30", "Podcast 1080p 30 fps"},
        {"hd-1080p25", "HD 1080p 25 fps"},
    };
    for (const ShellProjectTemplate &tpl : shellProjectTemplates) {
        QAction *action = projectTemplateMenu->addAction(QString::fromLatin1(tpl.label));
        const QString templateId = QString::fromLatin1(tpl.id);
        const QString templateLabel = QString::fromLatin1(tpl.label);
        connect(action, &QAction::triggered, this, [this, templateId, templateLabel] {
            newProjectFromTemplate(templateId, templateLabel);
        });
    }
    QMenu *styleMenu = fileMenu->addMenu(QStringLiteral("Apply Style &Template"));
    m_actStyleMenu = styleMenu->menuAction();
    m_actStyleMenu->setToolTip(QStringLiteral("Apply a style template's grade and motion to every video clip"));
    struct ShellStyleTemplate {
        const char *name;
        const char *label;
    };
    const ShellStyleTemplate shellStyleTemplates[] = {
        {"social-fast", "Fast Social Cut (teal-orange + punch-in)"},
        {"cinematic-slow", "Slow Cinematic (film fade)"},
        {"vlog-warm", "Warm Vlog (warm + zoom-in)"},
    };
    for (const ShellStyleTemplate &tpl : shellStyleTemplates) {
        QAction *action = styleMenu->addAction(QString::fromLatin1(tpl.label));
        const QString templateName = QString::fromLatin1(tpl.name);
        connect(action, &QAction::triggered, this, [this, templateName] {
            applyStyleTemplate(templateName);
        });
    }
    styleMenu->addSeparator();
    m_actCopyStyle = styleMenu->addAction(QStringLiteral("Copy Style from &Reference Project."));
    m_actCopyStyle->setToolTip(QStringLiteral("Analyse a reference .kdenlive project or session folder and apply its dominant grade and motion"));
    connect(m_actCopyStyle, &QAction::triggered, this, &MainWindow::copyStyleFromReference);
    QMenu *recutMenu = fileMenu->addMenu(QStringLiteral("Auto &Re-cut"));
    m_actRecutMenu = recutMenu->menuAction();
    m_actRecutMenu->setToolTip(QStringLiteral("Lay the bin's footage end to end on a new or empty video track in shots paced like a template or reference"));
    for (const ShellStyleTemplate &tpl : shellStyleTemplates) {
        const QString label = QString::fromLatin1(tpl.name) == QStringLiteral("social-fast")
            ? QStringLiteral("Fast Social Cut (0.8 s shots + look)")
            : QString::fromLatin1(tpl.name) == QStringLiteral("cinematic-slow")
                ? QStringLiteral("Slow Cinematic (4 s shots + look)")
                : QStringLiteral("Warm Vlog (2 s shots + look)");
        QAction *action = recutMenu->addAction(label);
        const QString templateName = QString::fromLatin1(tpl.name);
        connect(action, &QAction::triggered, this, [this, templateName] {
            applyRecutTemplate(templateName);
        });
    }
    recutMenu->addSeparator();
    m_actRecutReference = recutMenu->addAction(QStringLiteral("Re-cut to &Reference Pacing."));
    m_actRecutReference->setToolTip(QStringLiteral("Analyse a reference .kdenlive project or session folder and re-cut the bin's footage to its shot rhythm and look"));
    connect(m_actRecutReference, &QAction::triggered, this, &MainWindow::recutFromReference);
    fileMenu->addSeparator();
    QAction *actQuit = fileMenu->addAction(QStringLiteral("&Quit"));
    actQuit->setShortcut(QKeySequence::Quit);

    auto *editMenu = m_menuBar->addMenu(QStringLiteral("&Edit"));
    m_actUndo = editMenu->addAction(QStringLiteral("&Undo"));
    m_actUndo->setShortcut(QKeySequence::Undo);
    m_actRedo = editMenu->addAction(QStringLiteral("&Redo"));
    m_actRedo->setShortcut(QKeySequence(QStringLiteral("Ctrl+Shift+Z")));
    editMenu->addSeparator();
    m_actSplit = editMenu->addAction(QStringLiteral("&Split at Playhead"));
    m_actSplit->setShortcut(QKeySequence(QStringLiteral("Ctrl+K")));
    m_actLift = editMenu->addAction(QStringLiteral("&Lift (Delete, leave gap)"));
    m_actLift->setShortcut(QKeySequence(Qt::Key_Delete));
    m_actExtract = editMenu->addAction(QStringLiteral("E&xtract (Delete, close gap)"));
    m_actExtract->setShortcut(QKeySequence(QStringLiteral("Shift+Delete")));
    m_actDuplicate = editMenu->addAction(QStringLiteral("&Duplicate Clip"));
    m_actDuplicate->setShortcut(QKeySequence(QStringLiteral("Ctrl+D")));
    editMenu->addSeparator();
    // Keyboard route for moving clips, so dragging is never the only way.
    m_actNudgeLeft = editMenu->addAction(QStringLiteral("&Nudge Selection Left"));
    m_actNudgeLeft->setShortcut(QKeySequence(QStringLiteral("Ctrl+Alt+Left")));
    m_actNudgeLeft->setToolTip(QStringLiteral("Move the selected clips one frame earlier (Ctrl+Alt+Left)"));
    m_actNudgeRight = editMenu->addAction(QStringLiteral("Nudge Selection Rig&ht"));
    m_actNudgeRight->setShortcut(QKeySequence(QStringLiteral("Ctrl+Alt+Right")));
    m_actNudgeRight->setToolTip(QStringLiteral("Move the selected clips one frame later (Ctrl+Alt+Right)"));
    m_actMoveTrackUp = editMenu->addAction(QStringLiteral("Move Selection to Track &Above"));
    m_actMoveTrackUp->setShortcut(QKeySequence(QStringLiteral("Ctrl+Alt+Up")));
    m_actMoveTrackUp->setToolTip(QStringLiteral("Move the selected clips to the track above, of the same kind (Ctrl+Alt+Up)"));
    m_actMoveTrackDown = editMenu->addAction(QStringLiteral("Move Selection to Track &Below"));
    m_actMoveTrackDown->setShortcut(QKeySequence(QStringLiteral("Ctrl+Alt+Down")));
    m_actMoveTrackDown->setToolTip(QStringLiteral("Move the selected clips to the track below, of the same kind (Ctrl+Alt+Down)"));
    editMenu->addSeparator();
    m_actInsert = editMenu->addAction(QStringLiteral("&Insert Bin Clip at Playhead"));
    m_actInsert->setShortcut(QKeySequence(QStringLiteral("V")));
    m_actOverwrite = editMenu->addAction(QStringLiteral("&Overwrite Track with Bin Clip"));
    m_actOverwrite->setShortcut(QKeySequence(QStringLiteral("B")));
    editMenu->addSeparator();
    m_actMarkIn = editMenu->addAction(QStringLiteral("Mark Source &In"));
    m_actMarkIn->setShortcut(QKeySequence(QStringLiteral("I")));
    m_actMarkIn->setToolTip(QStringLiteral("Mark In at the source viewer's current frame; Insert/Overwrite will use that range"));
    m_actMarkOut = editMenu->addAction(QStringLiteral("Mark Source &Out"));
    m_actMarkOut->setShortcut(QKeySequence(QStringLiteral("O")));
    m_actMarkOut->setToolTip(QStringLiteral("Mark Out at the source viewer's current frame; Insert/Overwrite will use that range"));
    m_actClearRange = editMenu->addAction(QStringLiteral("&Clear Source In/Out"));
    m_actClearRange->setShortcut(QKeySequence(QStringLiteral("Shift+I")));
    m_actClearRange->setToolTip(QStringLiteral("Clear the selected source's In/Out marks (back to the whole clip)"));
    editMenu->addSeparator();
    m_actAddTitle = editMenu->addAction(QStringLiteral("Add &Title at Playhead"));
    m_actAddTitle->setShortcut(QKeySequence(QStringLiteral("Ctrl+T")));
    m_actAddTitle->setToolTip(QStringLiteral("Add a native title clip on the active video track at the playhead"));
    m_actEditTitle = editMenu->addAction(QStringLiteral("Edit T&itle…"));
    m_actEditTitle->setToolTip(QStringLiteral("Edit the text, font size and foreground colour of the selected title clip"));
    editMenu->addSeparator();
    m_actToggleFavorite = editMenu->addAction(QStringLiteral("Toggle &Favorite"));
    m_actToggleFavorite->setShortcut(QKeySequence(QStringLiteral("F")));
    m_actToggleFavorite->setToolTip(QStringLiteral("Mark or unmark the selected Library source as a favorite"));
    m_actEditKeywords = editMenu->addAction(QStringLiteral("Edit &Keywords..."));
    m_actEditKeywords->setToolTip(QStringLiteral("Edit keywords for the selected Library source"));
    editMenu->addSeparator();
    m_actPalette = editMenu->addAction(QStringLiteral("Command &Palette…"));
    m_actPalette->setShortcut(QKeySequence(QStringLiteral("Ctrl+Shift+P")));
    m_actShortcuts = editMenu->addAction(QStringLiteral("&Keyboard Shortcuts…"));
    m_actShortcuts->setShortcut(QKeySequence(QStringLiteral("Ctrl+Shift+,")));

    auto *timelineMenu = m_menuBar->addMenu(QStringLiteral("&Timeline"));
    m_actAddMarker = timelineMenu->addAction(QStringLiteral("&Add Marker at Playhead"));
    m_actAddMarker->setShortcut(QKeySequence(QStringLiteral("M")));
    m_actRemoveMarker = timelineMenu->addAction(QStringLiteral("&Remove Marker at Playhead"));
    m_actRemoveMarker->setShortcut(QKeySequence(QStringLiteral("Shift+M")));
    timelineMenu->addSeparator();
    QAction *actSetZone = timelineMenu->addAction(QStringLiteral("Set &Zone from Playhead"));
    actSetZone->setShortcut(QKeySequence(QStringLiteral("Ctrl+Shift+.")));
    QAction *actClearZone = timelineMenu->addAction(QStringLiteral("&Clear Zone"));
    timelineMenu->addSeparator();
    QAction *actAddVideoTrack = timelineMenu->addAction(QStringLiteral("Add &Video Track"));
    QAction *actAddAudioTrack = timelineMenu->addAction(QStringLiteral("Add &Audio Track"));
    QAction *actRemoveTrack = timelineMenu->addAction(QStringLiteral("Remove &Active Track"));
    timelineMenu->addSeparator();
    m_actSnap = timelineMenu->addAction(QStringLiteral("&Snap to Clip Edges, Markers and Zone"));
    m_actSnap->setCheckable(true);
    m_actSnap->setChecked(true);
    m_actSnap->setShortcut(QKeySequence(QStringLiteral("S")));
    timelineMenu->addSeparator();
    m_actJlCut = timelineMenu->addAction(QStringLiteral("Roll Audio Cut (&J/L Cut)..."));
    m_actJlCut->setToolTip(QStringLiteral("Move the audio edit point between the selected audio clip and its neighbour: positive = J-cut (incoming audio leads), negative = L-cut (outgoing audio trails)"));
    timelineMenu->addSeparator();
    QAction *actZoomIn = timelineMenu->addAction(QStringLiteral("Zoom &In"));
    actZoomIn->setShortcut(QKeySequence::ZoomIn);
    QAction *actZoomOut = timelineMenu->addAction(QStringLiteral("Zoom &Out"));
    actZoomOut->setShortcut(QKeySequence::ZoomOut);
    QAction *actZoomFit = timelineMenu->addAction(QStringLiteral("Zoom to &Fit"));
    actZoomFit->setShortcut(QKeySequence(QStringLiteral("0")));
    timelineMenu->addSeparator();
    m_actFollowPlayhead = timelineMenu->addAction(QStringLiteral("&Follow Playhead"));
    m_actFollowPlayhead->setCheckable(true);
    m_actFollowPlayhead->setChecked(true);
    m_actFollowPlayhead->setToolTip(QStringLiteral("Keep the playhead centred in a zoomed timeline during playback; panning manually pauses following"));
    m_actPlay = timelineMenu->addAction(QStringLiteral("&Play / Pause"));
    m_actPlay->setShortcut(QKeySequence(Qt::Key_Space));
    m_actPlay->setToolTip(QStringLiteral("Play or pause the front viewer (Space): Source plays the selected clip, Project plays the timeline"));
    m_actLoopZone = timelineMenu->addAction(QStringLiteral("&Loop Zone"));
    m_actLoopZone->setCheckable(true);
    m_actLoopZone->setToolTip(QStringLiteral("Repeat the timeline In/Out zone during playback until stopped"));
    m_actUseProxies = timelineMenu->addAction(QStringLiteral("Use &Proxies for Preview"));
    m_actUseProxies->setCheckable(true);
    m_actUseProxies->setChecked(m_useProxies);
    m_actUseProxies->setToolTip(QStringLiteral("Play and scrub from proxy media when proxies exist for the bin"));
    QAction *actPrevFrame = timelineMenu->addAction(QStringLiteral("Previous Frame"));
    actPrevFrame->setShortcut(QKeySequence(Qt::Key_Left));
    QAction *actNextFrame = timelineMenu->addAction(QStringLiteral("Next Frame"));
    actNextFrame->setShortcut(QKeySequence(Qt::Key_Right));
    QAction *actPrevMarker = timelineMenu->addAction(QStringLiteral("Previous Marker"));
    actPrevMarker->setShortcut(QKeySequence(QStringLiteral("Alt+Left")));
    QAction *actNextMarker = timelineMenu->addAction(QStringLiteral("Next Marker"));
    actNextMarker->setShortcut(QKeySequence(QStringLiteral("Alt+Right")));

    auto *effectsMenu = m_menuBar->addMenu(QStringLiteral("Effe&cts"));
    m_actAddEffect = effectsMenu->addAction(QStringLiteral("&Add Effect..."));
    m_actAddEffect->setShortcut(QKeySequence(QStringLiteral("Ctrl+E")));
    m_actEditEffect = effectsMenu->addAction(QStringLiteral("&Edit Effect…"));
    m_actRemoveEffect = effectsMenu->addAction(QStringLiteral("&Remove Effect"));
    effectsMenu->addSeparator();
    m_actAddTransition = effectsMenu->addAction(QStringLiteral("Add &Transition..."));

    auto *viewMenu = m_menuBar->addMenu(QStringLiteral("&View"));
    // Theme lives once, in Project settings; the action stays active for the
    // shortcut and the Command Palette entry without a duplicate menu item.
    m_actTheme = new QAction(QStringLiteral("&Dark Theme"), this);
    m_actTheme->setCheckable(true);
    m_actTheme->setChecked(m_themeDark);
    m_actTheme->setShortcut(QKeySequence(QStringLiteral("Ctrl+Shift+T")));
    Icons::setActionIcon(m_actTheme, QStringLiteral("sun-moon"));
    m_actTheme->setToolTip(QStringLiteral("Switch between the dark and light themes (Ctrl+Shift+T)"));
    addAction(m_actTheme);
    viewMenu->addAction(m_actPalette);
    viewMenu->addAction(m_actShortcuts);
    viewMenu->addSeparator();
    m_actFocusLibrary = viewMenu->addAction(QStringLiteral("Focus &Library"));
    m_actFocusLibrary->setShortcut(QKeySequence(QStringLiteral("Ctrl+1")));
    m_actFocusLibrary->setToolTip(QStringLiteral("Move keyboard focus to the Library (Ctrl+1)"));
    m_actFocusViewer = viewMenu->addAction(QStringLiteral("Focus &Viewer"));
    m_actFocusViewer->setShortcut(QKeySequence(QStringLiteral("Ctrl+2")));
    m_actFocusViewer->setToolTip(QStringLiteral("Move keyboard focus to the front viewer (Ctrl+2)"));
    m_actFocusTimeline = viewMenu->addAction(QStringLiteral("Focus &Timeline"));
    m_actFocusTimeline->setShortcut(QKeySequence(QStringLiteral("Ctrl+3")));
    m_actFocusTimeline->setToolTip(QStringLiteral("Move keyboard focus to the Timeline (Ctrl+3)"));
    m_actFocusInspector = viewMenu->addAction(QStringLiteral("Focus &Inspector"));
    m_actFocusInspector->setShortcut(QKeySequence(QStringLiteral("Ctrl+4")));
    m_actFocusInspector->setToolTip(QStringLiteral("Move keyboard focus to the Inspector (Ctrl+4)"));
    m_actFocusTimecode = viewMenu->addAction(QStringLiteral("Go to &Timecode"));
    m_actFocusTimecode->setShortcut(QKeySequence(QStringLiteral("Ctrl+G")));
    m_actFocusTimecode->setToolTip(QStringLiteral("Jump to the timecode field; Enter moves the playhead, Escape returns to the timeline (Ctrl+G)"));
    viewMenu->addSeparator();
    connect(m_actFocusLibrary, &QAction::triggered, this, [this] { focusPanel(QStringLiteral("library")); });
    connect(m_actFocusViewer, &QAction::triggered, this, [this] { focusPanel(QStringLiteral("viewer")); });
    connect(m_actFocusTimeline, &QAction::triggered, this, [this] { focusPanel(QStringLiteral("timeline")); });
    connect(m_actFocusInspector, &QAction::triggered, this, [this] { focusPanel(QStringLiteral("inspector")); });
    connect(m_actFocusTimecode, &QAction::triggered, this, &MainWindow::focusTimecodeField);

    // Reference top bar: icon-only tools grouped in rounded pills, left group
    // for file/edit tools and a right group for view and output tools.
    auto makePillToolbar = [&](const QString &title, const QString &objectName) {
        auto *bar = new QToolBar(title, m_titleBar);
        bar->setObjectName(objectName);
        bar->setProperty("pill", true);
        bar->setAttribute(Qt::WA_StyledBackground, true);
        bar->setMovable(false);
        bar->setFloatable(false);
        bar->setToolButtonStyle(Qt::ToolButtonIconOnly);
        bar->setIconSize(QSize(17, 17));
        bar->setFixedHeight(30);
        return bar;
    };
    m_toolBar = makePillToolbar(QStringLiteral("Main"), QStringLiteral("mainToolbar"));
    m_titleBar->setToolBar(m_toolBar);
    auto *viewToolBar = makePillToolbar(QStringLiteral("View"), QStringLiteral("viewToolbar"));
    m_titleBar->addToolBar(viewToolBar, true);
    // Title-bar pills keep only global tools. Editing, snap and zoom tools
    // live once, in the timeline tool row below.
    m_toolBar->addAction(actOpen);
    m_toolBar->addAction(actSave);
    viewToolBar->addAction(m_actPalette);
    viewToolBar->addAction(m_actSettings);
    viewToolBar->addAction(m_actSnapshot);
    // Far-right accent circle, matching the reference's round output button.
    auto *cornerBar = new QToolBar(QStringLiteral("Render"), m_titleBar);
    cornerBar->setObjectName(QStringLiteral("cornerToolbar"));
    cornerBar->setProperty("corner", true);
    cornerBar->setAttribute(Qt::WA_StyledBackground, true);
    cornerBar->setMovable(false);
    cornerBar->setFloatable(false);
    cornerBar->setToolButtonStyle(Qt::ToolButtonIconOnly);
    cornerBar->setIconSize(QSize(17, 17));
    cornerBar->setFixedSize(30, 30);
    {
        // A standalone button (not bound to the shared action) so its glyph
        // keeps the on-accent colour instead of the themed action icon.
        auto *renderButton = new QToolButton(cornerBar);
        renderButton->setObjectName(QStringLiteral("renderCornerButton"));
        renderButton->setToolButtonStyle(Qt::ToolButtonIconOnly);
        renderButton->setIconSize(QSize(17, 17));
        renderButton->setFixedSize(30, 30);
        const QColor onAccent = Theme::isDark() ? QColor(0x0b, 0x12, 0x20) : QColor(0xff, 0xff, 0xff);
        renderButton->setIcon(Icons::icon(QStringLiteral("clapperboard"), onAccent));
        renderButton->setToolTip(QStringLiteral("Open the Render dialog (Ctrl+Enter)"));
        renderButton->setAccessibleName(QStringLiteral("Render"));
        renderButton->setAccessibleDescription(QStringLiteral("Open the Render dialog (Ctrl+Enter)"));
        renderButton->setCursor(Qt::PointingHandCursor);
        connect(renderButton, &QToolButton::clicked, m_actRender, &QAction::trigger);
        connect(m_actRender, &QAction::changed, renderButton, [this, renderButton] {
            renderButton->setEnabled(m_actRender->isEnabled());
        });
        renderButton->setEnabled(m_actRender->isEnabled());
        cornerBar->addWidget(renderButton);
    }
    m_titleBar->addToolBar(cornerBar, true);
    auto setupToolbarAction = [&](QToolBar *bar, QAction *action, const QString &iconName,
                                  const QString &tip) {
        // Checkable pill toggles sit on a filled accent surface when on, so
        // their checked glyph uses the on-accent colour.
        Icons::setActionIcon(action, iconName, action->isCheckable());
        action->setToolTip(tip);
        if (auto *button = qobject_cast<QToolButton *>(bar->widgetForAction(action))) {
            button->setAccessibleName(action->iconText());
            button->setAccessibleDescription(tip);
            // Compact square hit target for the icon-only title-bar tools.
            button->setToolButtonStyle(Qt::ToolButtonIconOnly);
            button->setFixedSize(26, 26);
        }
    };
    // Every tool-bar action is icon-only (matching the compact reference top
    // bar); full labels stay in the menus, tooltips and accessible names.
    setupToolbarAction(m_toolBar, actOpen, QStringLiteral("folder-open"),
                       QStringLiteral("Open a .kdenlive project as a new session (Ctrl+O)"));
    setupToolbarAction(m_toolBar, actSave, QStringLiteral("save"),
                       QStringLiteral("Save a copy of the session project as .kdenlive (Ctrl+Shift+S)"));
    setupToolbarAction(viewToolBar, m_actPalette, QStringLiteral("command"),
                       QStringLiteral("Open the Command Palette (Ctrl+Shift+P)"));
    setupToolbarAction(viewToolBar, m_actSettings, QStringLiteral("settings"),
                       QStringLiteral("Settings: launcher defaults, project profile and appearance (Ctrl+,)"));
    setupToolbarAction(viewToolBar, m_actSnapshot, QStringLiteral("camera"),
                       QStringLiteral("Save a quick snapshot; a name typed in the Snapshots tab is used when present (Ctrl+Shift+V)"));
    m_actRender->setToolTip(QStringLiteral("Open the Render dialog (Ctrl+Enter)"));
    Icons::setActionIcon(m_actRender, QStringLiteral("clapperboard"));

    m_lblRevision = new QLabel(this);
    m_lblHistory = new QLabel(this);
    m_lblDuration = new QLabel(this);
    m_lblMode = new QLabel(this);
    m_lblSelection = new QLabel(this);
    m_lblSaveState = new QLabel(this);
    m_lblSaveState->setObjectName(QStringLiteral("saveStateLabel"));
    statusBar()->addWidget(m_lblRevision);
    statusBar()->addWidget(m_lblHistory);
    statusBar()->addWidget(m_lblDuration);
    statusBar()->addWidget(m_lblMode);
    statusBar()->addPermanentWidget(m_lblSaveState);
    statusBar()->addPermanentWidget(m_lblSelection);

    // Bottom tool strip (FCP-style): transport, timecode entry, snapping,
    // AI mode, theme and render, sitting right under the timeline.
    auto *strip = new QWidget(timelineHost);
    strip->setObjectName(QStringLiteral("toolStrip"));
    auto *stripLayout = new QHBoxLayout(strip);
    stripLayout->setContentsMargins(12, 5, 12, 5);
    stripLayout->setSpacing(4);
    // Thin vertical rule that groups the transport, timecode, meter, AI mode
    // and output controls without adding another box.
    auto addStripSeparator = [&]() {
        auto *rule = new QFrame(strip);
        rule->setObjectName(QStringLiteral("stripSeparator"));
        rule->setFrameShape(QFrame::NoFrame);
        rule->setFixedSize(1, 18);
        stripLayout->addSpacing(5);
        stripLayout->addWidget(rule);
        stripLayout->addSpacing(5);
    };
    auto addTransport = [&](const QString &iconName, const QString &tip, void (MainWindow::*slot)()) {
        auto *button = new QToolButton(strip);
        Icons::setButtonIcon(button, iconName, 17, false);
        button->setToolTip(tip);
        button->setAccessibleName(tip);
        button->setAccessibleDescription(tip);
        connect(button, &QToolButton::clicked, this, slot);
        stripLayout->addWidget(button);
        return button;
    };
    addTransport(QStringLiteral("chevron-first"), QStringLiteral("Previous Marker"), &MainWindow::prevMarker);
    auto *btnPrevFrame = new QToolButton(strip);
    Icons::setButtonIcon(btnPrevFrame, QStringLiteral("step-back"), 17, false);
    btnPrevFrame->setToolTip(QStringLiteral("Previous Frame"));
    btnPrevFrame->setAccessibleName(QStringLiteral("Previous Frame"));
    btnPrevFrame->setAccessibleDescription(QStringLiteral("Step one frame backward"));
    connect(btnPrevFrame, &QToolButton::clicked, this, [this] { stepFrames(-1); });
    stripLayout->addWidget(btnPrevFrame);
    m_btnPlay = new QToolButton(strip);
    Icons::setButtonIcon(m_btnPlay, QStringLiteral("play"), 18, false);
    m_btnPlay->setObjectName(QStringLiteral("playButton"));
    m_btnPlay->setToolTip(QStringLiteral("Play / Pause the front viewer (Space)"));
    m_btnPlay->setAccessibleName(QStringLiteral("Play or pause"));
    m_btnPlay->setAccessibleDescription(QStringLiteral("Play or pause the front viewer: Source plays the selected clip, Project plays the timeline"));
    m_btnPlay->setMinimumSize(40, 26);
    connect(m_btnPlay, &QToolButton::clicked, this, &MainWindow::togglePlayback);
    stripLayout->addWidget(m_btnPlay);
    auto *btnNextFrame = new QToolButton(strip);
    Icons::setButtonIcon(btnNextFrame, QStringLiteral("step-forward"), 17, false);
    btnNextFrame->setToolTip(QStringLiteral("Next Frame"));
    btnNextFrame->setAccessibleName(QStringLiteral("Next Frame"));
    btnNextFrame->setAccessibleDescription(QStringLiteral("Step one frame forward"));
    connect(btnNextFrame, &QToolButton::clicked, this, [this] { stepFrames(1); });
    stripLayout->addWidget(btnNextFrame);
    addTransport(QStringLiteral("chevron-last"), QStringLiteral("Next Marker"), &MainWindow::nextMarker);
    addStripSeparator();
    auto *tcLabel = new QLabel(QStringLiteral("TC"), strip);
    tcLabel->setObjectName(QStringLiteral("sectionLabel"));
    stripLayout->addWidget(tcLabel);
    m_timecodeEdit = new QLineEdit(strip);
    m_timecodeEdit->setObjectName(QStringLiteral("timecode"));
    m_timecodeEdit->setFixedWidth(120);
    m_timecodeEdit->setAlignment(Qt::AlignCenter);
    m_timecodeEdit->setToolTip(
        QStringLiteral("Timecode — type HH:MM:SS:FF (or a frame number) and press Enter to jump"));
    m_timecodeEdit->setText(QStringLiteral("00:00:00:00"));
    stripLayout->addWidget(m_timecodeEdit);
    addStripSeparator();
    m_audioMeter = new AudioMeterWidget(strip);
    stripLayout->addWidget(m_audioMeter);
    m_btnMute = new QToolButton(strip);
    m_btnMute->setObjectName(QStringLiteral("muteButton"));
    m_btnMute->setCheckable(true);
    m_btnMute->setFixedSize(26, 26);
    m_btnMute->setCursor(Qt::PointingHandCursor);
    stripLayout->addWidget(m_btnMute);
    m_volumeSlider = new QSlider(Qt::Horizontal, strip);
    m_volumeSlider->setObjectName(QStringLiteral("volumeSlider"));
    m_volumeSlider->setRange(0, 100);
    m_volumeSlider->setSingleStep(5);
    m_volumeSlider->setPageStep(10);
    m_volumeSlider->setFixedWidth(84);
    m_volumeSlider->setToolTip(QStringLiteral("Preview volume, saved between launches"));
    m_volumeSlider->setAccessibleName(QStringLiteral("Preview volume"));
    stripLayout->addWidget(m_volumeSlider);
    // Restore the saved preview audio level and mute state.
    {
        const int savedVolume = qBound(0, QSettings().value(QStringLiteral("playback/volume"), 100).toInt(), 100);
        const bool savedMuted = QSettings().value(QStringLiteral("playback/muted"), false).toBool();
        const QSignalBlocker volumeBlock(m_volumeSlider);
        const QSignalBlocker muteBlock(m_btnMute);
        m_volumeSlider->setValue(savedVolume);
        m_btnMute->setChecked(savedMuted);
        applyPreviewAudioSettings();
    }
    connect(m_btnMute, &QToolButton::toggled, this, [this](bool muted) {
        QSettings().setValue(QStringLiteral("playback/muted"), muted);
        applyPreviewAudioSettings();
        statusBar()->showMessage(muted ? QStringLiteral("Preview audio muted")
                                       : QStringLiteral("Preview audio on"),
                                 2000);
    });
    connect(m_volumeSlider, &QSlider::valueChanged, this, [this](int value) {
        QSettings().setValue(QStringLiteral("playback/volume"), value);
        applyPreviewAudioSettings();
        statusBar()->showMessage(QStringLiteral("Preview volume %1%").arg(value), 1500);
    });
    stripLayout->addStretch(1);
    auto *aiLabel = new QLabel(QStringLiteral("AI"), strip);
    aiLabel->setObjectName(QStringLiteral("sectionLabel"));
    stripLayout->addWidget(aiLabel);
    m_modeCombo = new QComboBox(strip);
    m_modeCombo->setToolTip(QStringLiteral("How edits from AI clients are treated: suggest only, co-edit, or autonomous"));
    stripLayout->addWidget(m_modeCombo);
    timelineLayout->addWidget(strip);

    // Timeline toolbar row above the ruler, as in the reference: clip tools on
    // the left, snap and zoom controls on the right.
    auto *timelineToolsRow = new QWidget(timelineHost);
    timelineToolsRow->setObjectName(QStringLiteral("timelineToolsRow"));
    auto *timelineToolsLayout = new QHBoxLayout(timelineToolsRow);
    timelineToolsLayout->setContentsMargins(0, 0, 0, 0);
    timelineToolsLayout->setSpacing(0);
    auto makeTimelineToolbar = [&](const QString &title, const QString &objectName) {
        auto *bar = new QToolBar(title, timelineToolsRow);
        bar->setObjectName(objectName);
        bar->setAttribute(Qt::WA_StyledBackground, true);
        bar->setMovable(false);
        bar->setFloatable(false);
        bar->setToolButtonStyle(Qt::ToolButtonIconOnly);
        bar->setIconSize(QSize(15, 15));
        return bar;
    };
    auto *timelineTools = makeTimelineToolbar(QStringLiteral("Timeline tools"),
                                              QStringLiteral("timelineToolbar"));
    auto *timelineToolsRight = makeTimelineToolbar(QStringLiteral("Timeline view"),
                                                   QStringLiteral("timelineToolbarRight"));
    timelineTools->addAction(m_actUndo);
    timelineTools->addAction(m_actRedo);
    timelineTools->addSeparator();
    timelineTools->addAction(m_actSplit);
    timelineTools->addAction(m_actLift);
    timelineTools->addAction(m_actExtract);
    timelineTools->addAction(m_actDuplicate);
    timelineTools->addSeparator();
    timelineTools->addAction(m_actAddMarker);
    timelineTools->addAction(m_actRemoveMarker);
    timelineToolsRight->addAction(m_actSnap);
    timelineToolsRight->addAction(m_actFollowPlayhead);
    timelineToolsRight->addSeparator();
    timelineToolsRight->addAction(actZoomOut);
    timelineToolsRight->addAction(actZoomIn);
    timelineToolsRight->addAction(actZoomFit);
    auto setupTimelineAction = [](QAction *action, const QString &iconName, const QString &tip) {
        Icons::setActionIcon(action, iconName, action->isCheckable());
        action->setToolTip(tip);
    };
    setupTimelineAction(m_actUndo, QStringLiteral("undo-2"),
                        QStringLiteral("Undo the last edit (Ctrl+Z)"));
    setupTimelineAction(m_actRedo, QStringLiteral("redo-2"),
                        QStringLiteral("Redo the next edit (Ctrl+Shift+Z)"));
    setupTimelineAction(m_actSplit, QStringLiteral("scissors"),
                        QStringLiteral("Split at Playhead (Ctrl+K)"));
    setupTimelineAction(m_actLift, QStringLiteral("trash-2"),
                        QStringLiteral("Lift the selection, leaving a gap (Delete)"));
    setupTimelineAction(m_actExtract, QStringLiteral("eraser"),
                        QStringLiteral("Extract the selection and close the gap (Shift+Delete)"));
    setupTimelineAction(m_actDuplicate, QStringLiteral("copy"),
                        QStringLiteral("Duplicate the selected clip (Ctrl+D)"));
    setupTimelineAction(m_actAddMarker, QStringLiteral("flag"),
                        QStringLiteral("Add a marker at the playhead (M)"));
    setupTimelineAction(m_actRemoveMarker, QStringLiteral("flag-off"),
                        QStringLiteral("Remove the marker at the playhead (Shift+M)"));
    setupTimelineAction(m_actSnap, QStringLiteral("magnet"),
                        QStringLiteral("Snap to clip edges, markers and zone (S)"));
    setupTimelineAction(m_actFollowPlayhead, QStringLiteral("skip-forward"),
                        QStringLiteral("Follow the playhead while zoomed; manual panning pauses it"));
    setupTimelineAction(actZoomOut, QStringLiteral("zoom-out"),
                        QStringLiteral("Zoom out on the timeline (Ctrl+-)"));
    setupTimelineAction(actZoomIn, QStringLiteral("zoom-in"),
                        QStringLiteral("Zoom in on the timeline (Ctrl++)"));
    setupTimelineAction(actZoomFit, QStringLiteral("maximize"),
                        QStringLiteral("Zoom to fit the whole timeline (0)"));
    for (QToolBar *bar : {timelineTools, timelineToolsRight}) {
        for (QAction *action : bar->actions()) {
            if (auto *button = qobject_cast<QToolButton *>(bar->widgetForAction(action))) {
                button->setFixedSize(22, 22);
                button->setToolButtonStyle(Qt::ToolButtonIconOnly);
                button->setAccessibleName(action->iconText());
                button->setAccessibleDescription(action->toolTip());
            }
        }
    }
    // The left toolbar expands across the row instead of taking only its size
    // hint. QToolBarLayout needs a few pixels more than that hint once the
    // stylesheet padding applies, which otherwise hides Remove Marker behind
    // the overflow button.
    m_gestureLabel = new QLabel(timelineToolsRow);
    m_gestureLabel->setObjectName(QStringLiteral("gestureReadout"));
    m_gestureLabel->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
    m_gestureLabel->setToolTip(QStringLiteral("Start, end and duration of the clip being moved or trimmed"));
    m_gestureLabel->hide();
    timelineToolsLayout->addWidget(timelineTools, 1);
    timelineToolsLayout->addWidget(m_gestureLabel, 0);
    timelineToolsLayout->addWidget(timelineToolsRight, 0);
    timelineLayout->insertWidget(0, timelineToolsRow);

    // Connections.
    connect(m_actSettings, &QAction::triggered, this, &MainWindow::openProjectSettings);
    connect(m_actPalette, &QAction::triggered, this, &MainWindow::openCommandPalette);
    connect(m_actShortcuts, &QAction::triggered, this, &MainWindow::openShortcutsDialog);
    connect(m_actSnapshot, &QAction::triggered, this, [this] { saveQuickSnapshot(); });
    connect(m_actTheme, &QAction::toggled, this, [this](bool dark) {
        if (dark != m_themeDark) {
            setThemeDark(dark);
        }
    });
    connect(m_timecodeEdit, &QLineEdit::returnPressed, this, &MainWindow::onTimecodeEntered);
    m_timecodeEdit->installEventFilter(this);
    connect(m_bin, &QListWidget::currentRowChanged, this, [this](int row) {
        // Picking a Library clip brings the Source side of the viewer
        // forward. refreshBin blocks bin signals while repopulating, so a
        // status refresh does not steal the Project view.
        if (row >= 0) {
            setViewerMode(true);
        }
        refreshSourceViewer();
        refreshLibraryDetails();
    });
    connect(m_bin, &QListWidget::itemSelectionChanged, this, [this] {
        refreshLibraryDetails();
        updateActions();
    });
    connect(m_libraryUnusedOnly, &QToolButton::toggled, this, [this](bool) { applyBinFilter(); });
    connect(m_timeline, &TimelineWidget::filesDropped, this, &MainWindow::onTimelineFilesDropped);
    connect(m_timeline, &TimelineWidget::emptyActionRequested, this, [this] {
        if (m_timeline && m_timeline->emptyActionText() == QStringLiteral("Open Project")) {
            chooseProject();
        } else {
            chooseMedia();
        }
    });
    // Lazy library thumbnails: fetch only tiles that scroll into view.
    m_bin->viewport()->installEventFilter(this);
    connect(m_bin->verticalScrollBar(), &QScrollBar::valueChanged, this,
            [this](int) { requestVisibleThumbnails(); });
    connect(m_libraryKind, QOverload<int>::of(&QComboBox::currentIndexChanged), this,
            [this](int) { applyBinFilter(); });
    connect(m_timeline, &TimelineWidget::markerMoveRequested, this, &MainWindow::onMarkerMoveRequested);
    connect(actOpen, &QAction::triggered, this, &MainWindow::chooseProject);
    connect(actSave, &QAction::triggered, this, &MainWindow::saveAs);
    connect(actQuit, &QAction::triggered, this, &QWidget::close);
    connect(m_actRender, &QAction::triggered, this, &MainWindow::renderRange);
    connect(m_actImportEdl, &QAction::triggered, this, &MainWindow::importEdl);
    connect(m_actImportFcpxml, &QAction::triggered, this, &MainWindow::importFcpxml);
    connect(m_actExportEdl, &QAction::triggered, this, &MainWindow::exportEdl);
    connect(m_actExportFcpxml, &QAction::triggered, this, &MainWindow::exportFcpxml);
    connect(actExportArchive, &QAction::triggered, this, &MainWindow::exportProjectArchiveInteractive);
    connect(actRestoreArchive, &QAction::triggered, this, &MainWindow::restoreProjectArchiveInteractive);
    connect(m_actProxies, &QAction::triggered, this, &MainWindow::generateProxiesInteractive);
    connect(m_actUseProxies, &QAction::toggled, this, &MainWindow::toggleProxiesFromAction);
    connect(m_actUndo, &QAction::triggered, this, &MainWindow::undo);
    connect(m_actRedo, &QAction::triggered, this, &MainWindow::redo);
    connect(m_actSplit, &QAction::triggered, this, &MainWindow::splitAtPlayhead);
    connect(m_actLift, &QAction::triggered, this, &MainWindow::liftSelection);
    connect(m_actExtract, &QAction::triggered, this, &MainWindow::extractSelection);
    connect(m_actDuplicate, &QAction::triggered, this, &MainWindow::duplicateSelection);
    connect(m_actNudgeLeft, &QAction::triggered, this, [this] { nudgeSelection(-1, 0); });
    connect(m_actNudgeRight, &QAction::triggered, this, [this] { nudgeSelection(1, 0); });
    connect(m_actMoveTrackUp, &QAction::triggered, this, [this] { nudgeSelection(0, -1); });
    connect(m_actMoveTrackDown, &QAction::triggered, this, [this] { nudgeSelection(0, 1); });
    connect(m_actInsert, &QAction::triggered, this, &MainWindow::insertFromBin);
    connect(m_actOverwrite, &QAction::triggered, this, &MainWindow::overwriteFromBin);
    connect(m_actMarkIn, &QAction::triggered, this, [this] { sourceMarkIn(); });
    connect(m_actMarkOut, &QAction::triggered, this, [this] { sourceMarkOut(); });
    connect(m_actClearRange, &QAction::triggered, this, [this] { clearSourceMarks(); });
    connect(m_actAddMarker, &QAction::triggered, this, &MainWindow::addMarkerAtPlayhead);
    connect(m_actRemoveMarker, &QAction::triggered, this, &MainWindow::removeMarkerAtPlayhead);
    connect(m_actAddTitle, &QAction::triggered, this, &MainWindow::addTitleAtPlayhead);
    connect(m_actEditTitle, &QAction::triggered, this, &MainWindow::editTitle);
    connect(m_actToggleFavorite, &QAction::triggered, this, &MainWindow::toggleFavoriteSelected);
    connect(m_actEditKeywords, &QAction::triggered, this, &MainWindow::editKeywordsSelected);
    connect(m_btnFavorite, &QPushButton::clicked, this, &MainWindow::toggleFavoriteSelected);
    connect(m_btnKeywords, &QPushButton::clicked, this, &MainWindow::editKeywordsSelected);
    connect(m_libraryFavoritesOnly, &QToolButton::toggled, this, [this](bool) { applyBinFilter(); });
    connect(m_bin, &QListWidget::customContextMenuRequested, this, [this](const QPoint &pos) {
        QListWidgetItem *item = m_bin->itemAt(pos);
        if (!item) {
            return;
        }
        // Right-clicking an unselected tile selects it alone; right-clicking a
        // tile that is already part of a multi-selection keeps the selection.
        if (!item->isSelected()) {
            m_bin->clearSelection();
            item->setSelected(true);
        }
        m_bin->setCurrentItem(item);
        const QStringList ids = selectedSourceIds();
        const int selectedCount = ids.size();
        const bool favorite = item->data(Library::RoleFavorite).toBool();
        const bool editable = !m_readOnly && !m_session.sessionDir().isEmpty();
        const QString itemSourceId = item->data(Library::RoleSourceId).toString();
        const QString proxyState = item->data(Library::RoleProxy).toString();
        const QString resource = sourceById(itemSourceId).value(QStringLiteral("resource")).toString();
        const bool hasFile = !resource.isEmpty() && !resource.startsWith(QLatin1Char('<'))
            && QFileInfo::exists(resource);
        const bool used = item->data(Library::RoleUsageCount).toInt() > 0;
        QMenu menu(this);
        QAction *previewAction = menu.addAction(QStringLiteral("Preview in Source"));
        menu.addSeparator();
        QAction *insertAction = menu.addAction(QStringLiteral("Insert at Playhead"));
        QAction *overwriteAction = menu.addAction(QStringLiteral("Overwrite at Playhead"));
        QAction *revealTimelineAction = menu.addAction(QStringLiteral("Reveal on Timeline"));
        revealTimelineAction->setEnabled(used);
        menu.addSeparator();
        QAction *favoriteAction = nullptr;
        if (selectedCount > 1) {
            favoriteAction = menu.addAction(QStringLiteral("Toggle Favorite for %1 Clips").arg(selectedCount));
        } else {
            favoriteAction = menu.addAction(favorite ? QStringLiteral("Remove from Favorites")
                                                     : QStringLiteral("Mark as Favorite"));
        }
        favoriteAction->setEnabled(editable);
        QAction *keywordsAction = menu.addAction(
            selectedCount > 1 ? QStringLiteral("Edit Keywords for %1 Clips...").arg(selectedCount)
                              : QStringLiteral("Edit Keywords..."));
        keywordsAction->setEnabled(editable);
        // Proxy controls follow the clicked tile: build for a candidate,
        // rebuild/delete when a proxy exists. Applied to every selected tile.
        QAction *buildProxyAction = nullptr;
        QAction *rebuildProxyAction = nullptr;
        QAction *deleteProxyAction = nullptr;
        if (proxyState == QLatin1String("candidate")) {
            buildProxyAction = menu.addAction(QStringLiteral("Build Proxy"));
            buildProxyAction->setEnabled(editable);
        } else if (proxyState == QLatin1String("proxied")
                   || proxyState == QLatin1String("stale")) {
            rebuildProxyAction = menu.addAction(
                proxyState == QLatin1String("stale") ? QStringLiteral("Rebuild Proxy (Stale)")
                                                     : QStringLiteral("Rebuild Proxy"));
            rebuildProxyAction->setEnabled(editable);
            deleteProxyAction = menu.addAction(QStringLiteral("Delete Proxy"));
            deleteProxyAction->setEnabled(editable);
        }
        menu.addSeparator();
        QAction *revealExplorerAction = menu.addAction(QStringLiteral("Reveal in Explorer"));
        revealExplorerAction->setEnabled(hasFile);
        QAction *removeAction = menu.addAction(
            selectedCount > 1 ? QStringLiteral("Remove %1 Items from Bin").arg(selectedCount)
                              : QStringLiteral("Remove from Bin"));
        removeAction->setEnabled(editable);
        QAction *chosen = menu.exec(m_bin->viewport()->mapToGlobal(pos));
        if (!chosen) {
            return;
        }
        if (chosen == previewAction) {
            setViewerMode(true);
            refreshSourceViewer();
        } else if (chosen == insertAction) {
            insertFromBin();
        } else if (chosen == overwriteAction) {
            overwriteFromBin();
        } else if (chosen == revealTimelineAction) {
            revealSelectedOnTimeline();
        } else if (chosen == favoriteAction) {
            toggleFavoriteSelected();
        } else if (chosen == keywordsAction) {
            editKeywordsSelected();
        } else if (buildProxyAction && chosen == buildProxyAction) {
            buildProxyForSelected(false);
        } else if (rebuildProxyAction && chosen == rebuildProxyAction) {
            buildProxyForSelected(true);
        } else if (deleteProxyAction && chosen == deleteProxyAction) {
            deleteProxyForSelected();
        } else if (chosen == revealExplorerAction) {
            revealSelectedInExplorer();
        } else if (chosen == removeAction) {
            removeSelectedFromBin();
        }
    });
    connect(actSetZone, &QAction::triggered, this, &MainWindow::setZoneAtPlayhead);
    connect(actClearZone, &QAction::triggered, this, &MainWindow::clearZone);
    connect(actAddVideoTrack, &QAction::triggered, this, &MainWindow::addTrack);
    connect(actAddAudioTrack, &QAction::triggered, this, &MainWindow::addAudioTrack);
    connect(actRemoveTrack, &QAction::triggered, this, &MainWindow::removeTrack);
    connect(m_actSnap, &QAction::toggled, this, [this](bool enabled) {
        m_timeline->setSnapEnabled(enabled);
        statusBar()->showMessage(enabled ? QStringLiteral("Snapping on") : QStringLiteral("Snapping off"), 2500);
    });
    connect(actZoomIn, &QAction::triggered, this, &MainWindow::zoomIn);
    connect(actZoomOut, &QAction::triggered, this, &MainWindow::zoomOut);
    connect(actZoomFit, &QAction::triggered, this, &MainWindow::zoomFit);
    connect(m_actPlay, &QAction::triggered, this, &MainWindow::togglePlayback);
    connect(m_actLoopZone, &QAction::toggled, this, [this](bool enabled) {
        setLoopZoneEnabled(enabled);
        int loopStart = 0;
        int loopEnd = -1;
        if (enabled && playbackLoopRange(&loopStart, &loopEnd)) {
            statusBar()->showMessage(
                QStringLiteral("Loop zone on: frames %1-%2").arg(loopStart).arg(loopEnd), 3000);
        } else if (enabled) {
            statusBar()->showMessage(
                QStringLiteral("Loop zone armed: set a zone with Ctrl+Shift+. to repeat it"), 3500);
        } else {
            statusBar()->showMessage(QStringLiteral("Loop zone off"), 2000);
        }
    });
    connect(actPrevFrame, &QAction::triggered, this, [this] { stepFrames(-1); });
    connect(actNextFrame, &QAction::triggered, this, [this] { stepFrames(1); });
    connect(actPrevMarker, &QAction::triggered, this, &MainWindow::prevMarker);
    connect(actNextMarker, &QAction::triggered, this, &MainWindow::nextMarker);
    connect(m_actFollowPlayhead, &QAction::toggled, this, [this](bool follow) {
        if (m_timeline && m_timeline->followPlayhead() != follow) {
            m_timeline->setFollowPlayhead(follow);
        }
        statusBar()->showMessage(follow ? QStringLiteral("Follow playhead on")
                                        : QStringLiteral("Follow playhead off"), 2500);
    });
    connect(m_timeline, &TimelineWidget::followPlayheadChanged, this, [this](bool follow) {
        if (m_actFollowPlayhead) {
            const QSignalBlocker blocker(m_actFollowPlayhead);
            m_actFollowPlayhead->setChecked(follow);
        }
        if (!follow) {
            statusBar()->showMessage(
                QStringLiteral("Follow playhead paused: the view was panned manually"), 4000);
        }
    });
    connect(m_timeline, &TimelineWidget::gestureInfoChanged, this, [this](const QString &text) {
        if (!m_gestureLabel) {
            return;
        }
        m_gestureLabel->setText(text);
        m_gestureLabel->setVisible(!text.isEmpty());
    });
    connect(m_actAddEffect, &QAction::triggered, this, &MainWindow::addEffect);
    connect(m_actEditEffect, &QAction::triggered, this, &MainWindow::editEffect);
    connect(m_actRemoveEffect, &QAction::triggered, this, &MainWindow::removeEffect);
    connect(btnAddEffect, &QPushButton::clicked, this, &MainWindow::addEffect);
    connect(btnEditEffect, &QPushButton::clicked, this, &MainWindow::editEffect);
    connect(btnRemoveEffect, &QPushButton::clicked, this, &MainWindow::removeEffect);
    connect(m_actJlCut, &QAction::triggered, this, &MainWindow::jlCutSelected);
    connect(m_actAddTransition, &QAction::triggered, this, &MainWindow::addTransition);
    connect(btnAddTransition, &QPushButton::clicked, this, &MainWindow::addTransition);
    connect(btnEditTransition, &QPushButton::clicked, this, &MainWindow::editTransition);
    connect(btnRemoveTransition, &QPushButton::clicked, this, &MainWindow::removeTransition);
    connect(m_transitionsList, &QListWidget::itemDoubleClicked, this,
            [this](QListWidgetItem *) { editTransition(); });
    connect(m_transitionsList, &QListWidget::currentRowChanged, this, [this](int) { updateActions(); });
    connect(btnInsert, &QPushButton::clicked, this, &MainWindow::insertFromBin);
    connect(btnOverwrite, &QPushButton::clicked, this, &MainWindow::overwriteFromBin);
    connect(btnImport, &QPushButton::clicked, this, &MainWindow::chooseMedia);
    connect(actImportMedia, &QAction::triggered, this, &MainWindow::chooseMedia);
    connect(btnApprove, &QPushButton::clicked, this, &MainWindow::approveSelected);
    connect(btnReject, &QPushButton::clicked, this, &MainWindow::rejectSelected);
    connect(m_modeCombo, QOverload<int>::of(&QComboBox::currentIndexChanged), this, &MainWindow::onModeChanged);
    connect(m_binFilter, &QLineEdit::textChanged, this, [this](const QString &) { applyBinFilter(); });
    connect(m_effectsList, &QListWidget::itemDoubleClicked, this, [this](QListWidgetItem *) { editEffect(); });
    connect(m_effectsList, &QListWidget::currentRowChanged, this, [this](int) { updateActions(); });
    connect(m_approvalsList, &QListWidget::currentRowChanged, this, [this](int) { onApprovalSelectionChanged(); });
    connect(m_timeline, &TimelineWidget::playheadChanged, this, [this](int frame) {
        // A manual scrub or wheel seek takes over from playback.
        if (isPlaying()) {
            stopPlayback();
        }
        setViewerMode(false);
        onPlayheadChanged(frame);
    });
    connect(m_timeline, &TimelineWidget::selectionChanged, this, [this] {
        setViewerMode(false);
        onSelectionChanged();
    });
    connect(m_timeline, &TimelineWidget::clipMoveRequested, this, &MainWindow::onClipMoveRequested);
    connect(m_timeline, &TimelineWidget::clipsMoveRequested, this, &MainWindow::onClipsMoveRequested);
    connect(m_timeline, &TimelineWidget::clipTrimRequested, this, &MainWindow::onClipTrimRequested);
    connect(m_timeline, &TimelineWidget::clipRippleTrimRequested, this,
            &MainWindow::onClipRippleTrimRequested);
    connect(m_timeline, &TimelineWidget::trackStateToggleRequested, this, &MainWindow::onTrackStateToggleRequested);
    connect(m_timeline, &TimelineWidget::trackReorderRequested, this, &MainWindow::onTrackReorderRequested);
    connect(m_timeline, &TimelineWidget::activeTrackChanged, this, &MainWindow::onActiveTrackChanged);
    connect(m_timeline, &TimelineWidget::markerEditRequested, this, &MainWindow::editMarker);
    connect(m_timeline, &TimelineWidget::viewChanged, this, [this] {
        if (m_timeline->isZoomed()) {
            const QSignalBlocker blocker(m_timelineScroll);
            const int start = qRound(m_timeline->viewStart());
            const int frames = qRound(m_timeline->viewFrames());
            m_timelineScroll->setRange(0, qMax(0, static_cast<int>(m_timeline->totalFrames()) - frames));
            m_timelineScroll->setPageStep(qMax(1, frames));
            m_timelineScroll->setSingleStep(qMax(1, frames / 10));
            m_timelineScroll->setValue(start);
            m_timelineScroll->setEnabled(true);
        } else {
            m_timelineScroll->setEnabled(false);
        }
        updateStatusBar();
    });
    connect(m_timelineScroll, &QScrollBar::valueChanged, this, [this](int value) {
        if (m_timeline->isZoomed()) {
            m_timeline->setViewStart(value);
        }
    });

    m_previewTimer.setSingleShot(true);
    m_previewTimer.setInterval(140);
    connect(&m_previewTimer, &QTimer::timeout, this, [this] { loadPreview(m_playhead); });

    m_playTimer.setInterval(40);
    connect(&m_playTimer, &QTimer::timeout, this, [this] {
        if (m_playhead >= m_status.value(QStringLiteral("duration_frames")).toInt()) {
            stopPlayback();
            return;
        }
        stepFrames(1);
    });

    // Real-time playback: advances the playhead from the wall clock while a
    // preview clip plays, and rolls to the next chunk at chunk boundaries.
    m_playbackTimer.setInterval(33);
    connect(&m_playbackTimer, &QTimer::timeout, this, &MainWindow::onPlaybackTick);
    m_sourcePlayTimer.setInterval(33);
    connect(&m_sourcePlayTimer, &QTimer::timeout, this, &MainWindow::onSourcePlaybackTick);

    // Render queue worker: runs `widevideo queue <session> run` and polls the
    // queue state (lock-free `render.queue`) until the worker exits.
    m_queuePollTimer.setInterval(400);
    connect(&m_queuePollTimer, &QTimer::timeout, this, [this] { refreshQueue(); });
    m_queueWorker = new QProcess(this);
    ProcessUtil::hideChildWindow(*m_queueWorker);
    connect(m_queueWorker, QOverload<int, QProcess::ExitStatus>::of(&QProcess::finished), this,
            [this](int exitCode, QProcess::ExitStatus) { onQueueWorkerFinished(exitCode); });

    // Periodically ask the host for a crash-safety snapshot. `session.autosave`
    // is idempotent, so an idle window does no disk writes.
    m_autosaveTimer.setInterval(30000);
    connect(&m_autosaveTimer, &QTimer::timeout, this, [this] { autosaveNow(); });

    // Panel shortcut overlay: press ? to list the shortcuts for the focused
    // panel; any key closes it again.
    m_shortcutOverlay = new QFrame(this);
    m_shortcutOverlay->setObjectName(QStringLiteral("panelShortcutOverlay"));
    m_shortcutOverlay->setFocusPolicy(Qt::NoFocus);
    m_shortcutOverlay->setAttribute(Qt::WA_TransparentForMouseEvents, true);
    auto *overlayLayout = new QVBoxLayout(m_shortcutOverlay);
    overlayLayout->setContentsMargins(18, 14, 18, 14);
    overlayLayout->setSpacing(8);
    m_shortcutOverlayTitle = new QLabel(m_shortcutOverlay);
    m_shortcutOverlayTitle->setObjectName(QStringLiteral("panelShortcutOverlayTitle"));
    overlayLayout->addWidget(m_shortcutOverlayTitle);
    m_shortcutOverlayList = new QLabel(m_shortcutOverlay);
    m_shortcutOverlayList->setObjectName(QStringLiteral("panelShortcutOverlayList"));
    m_shortcutOverlayList->setTextFormat(Qt::PlainText);
    m_shortcutOverlayList->setAlignment(Qt::AlignLeft | Qt::AlignTop);
    overlayLayout->addWidget(m_shortcutOverlayList);
    m_shortcutOverlay->hide();

    // Toast for short confirmations such as saved snapshots.
    m_toast = new QFrame(this);
    m_toast->setObjectName(QStringLiteral("toast"));
    m_toast->setFocusPolicy(Qt::NoFocus);
    m_toast->setAttribute(Qt::WA_TransparentForMouseEvents, false);
    auto *toastLayout = new QVBoxLayout(m_toast);
    toastLayout->setContentsMargins(14, 10, 14, 10);
    toastLayout->setSpacing(2);
    m_toastTitle = new QLabel(m_toast);
    m_toastTitle->setObjectName(QStringLiteral("toastTitle"));
    toastLayout->addWidget(m_toastTitle);
    m_toastDetail = new QLabel(m_toast);
    m_toastDetail->setObjectName(QStringLiteral("toastDetail"));
    toastLayout->addWidget(m_toastDetail);
    m_toastAction = new QPushButton(QStringLiteral("Open Folder"), m_toast);
    m_toastAction->setObjectName(QStringLiteral("toastAction"));
    m_toastAction->setVisible(false);
    toastLayout->addWidget(m_toastAction);
    connect(m_toastAction, &QPushButton::clicked, this, [this] {
        const QString folder = m_toastActionFolder;
        if (!folder.isEmpty()) {
            if (m_smokeMode) {
                statusBar()->showMessage(
                    QStringLiteral("Open Folder: %1").arg(QDir::toNativeSeparators(folder)), 3000);
            } else {
                QDesktopServices::openUrl(QUrl::fromLocalFile(folder));
            }
        }
        if (m_toast) {
            m_toast->hide();
        }
        m_toastTimer.stop();
    });
    m_toast->hide();
    m_toastTimer.setSingleShot(true);
    m_toastTimer.setInterval(3200);
    connect(&m_toastTimer, &QTimer::timeout, this, [this] {
        if (m_toast) {
            m_toast->hide();
        }
    });

    registerCommands();
    applyShortcutOverrides();

    updateActions();
    updateStatusBar();
}

void MainWindow::fitToScreen() {
    if (m_smokeMode) {
        return;
    }
    // A saved layout wins over the display defaults so the user's window size,
    // dock arrangement and Inspector tab come back on the next launch.
    if (restoreWindowLayout()) {
        m_layoutRestored = true;
        return;
    }
    QScreen *screen = QGuiApplication::screenAt(QCursor::pos());
    if (!screen) {
        screen = QGuiApplication::primaryScreen();
    }
    if (!screen) {
        return;
    }
    const QRect available = screen->availableGeometry();
    if (!available.isValid()) {
        return;
    }
    const QSize desired(1440, 900);
    const QSize target = fittedWindowSize(desired, available.size());
    resize(target);
    if (target == desired) {
        move(available.topLeft() + QPoint((available.width() - target.width()) / 2,
                                          (available.height() - target.height()) / 2));
        return;
    }
    // The design size does not fit this display (a 1280x720 panel, or a
    // high-DPI screen whose logical work area is smaller). Fill the available
    // work area maximized so the window matches the display; the fitted size
    // stays as the restore geometry.
    move(available.topLeft());
    setWindowState(windowState() | Qt::WindowMaximized);
}

QString MainWindow::sessionDisplayName() const {
    if (m_session.sessionDir().isEmpty()) {
        return QStringLiteral("no session");
    }
    return QFileInfo(m_session.sessionDir()).fileName();
}

double MainWindow::projectFps() const {
    return Timecode::profileFps(m_status.value(QStringLiteral("profile")).toObject());
}

// ---------------------------------------------------------------------------
// Shell 2.0: commands, shortcuts, theme, recovery, snapshots, project settings

void MainWindow::registerCommands() {
    m_commands.clear();
    auto add = [this](const QString &id, const QString &title, QAction *action) {
        if (action) {
            m_commands.append(CommandEntry{id, title, QString(), action});
        }
    };
    std::function<QAction *(QMenu *, const QString &)> findInMenu =
        [&findInMenu](QMenu *menu, const QString &textPrefix) -> QAction * {
        for (QAction *action : menu->actions()) {
            if (action->menu()) {
                if (QAction *nested = findInMenu(action->menu(), textPrefix)) {
                    return nested;
                }
            }
            if (action->text().startsWith(textPrefix)) {
                return action;
            }
        }
        return nullptr;
    };
    auto findAction = [this, &findInMenu](const QString &menuTitle, const QString &textPrefix) -> QAction * {
        for (QAction *menuAction : m_menuBar->actions()) {
            if (!menuAction->menu() || menuAction->text() != menuTitle) {
                continue;
            }
            return findInMenu(menuAction->menu(), textPrefix);
        }
        return nullptr;
    };
    add(QStringLiteral("file.open"), QStringLiteral("Open Project…"), findAction(QStringLiteral("&File"), QStringLiteral("&Open Project")));
    add(QStringLiteral("file.save_as"), QStringLiteral("Save Project As…"), findAction(QStringLiteral("&File"), QStringLiteral("Save Project &As")));
    add(QStringLiteral("file.import_media"), QStringLiteral("Import Media…"), findAction(QStringLiteral("&File"), QStringLiteral("Import &Media")));
    add(QStringLiteral("file.project_settings"), QStringLiteral("Settings…"), m_actSettings);
    add(QStringLiteral("file.snapshot"), QStringLiteral("Save Snapshot…"), m_actSnapshot);
    add(QStringLiteral("file.render"), QStringLiteral("Render…"), m_actRender);
    add(QStringLiteral("file.quit"), QStringLiteral("Quit"), findAction(QStringLiteral("&File"), QStringLiteral("&Quit")));
    add(QStringLiteral("file.proxies"), QStringLiteral("Generate Proxies for Library"), m_actProxies);
    add(QStringLiteral("edit.undo"), QStringLiteral("Undo"), m_actUndo);
    add(QStringLiteral("edit.redo"), QStringLiteral("Redo"), m_actRedo);
    add(QStringLiteral("edit.split"), QStringLiteral("Split at Playhead"), m_actSplit);
    add(QStringLiteral("edit.lift"), QStringLiteral("Lift (delete, leave gap)"), m_actLift);
    add(QStringLiteral("edit.extract"), QStringLiteral("Extract (delete, close gap)"), m_actExtract);
    add(QStringLiteral("edit.duplicate"), QStringLiteral("Duplicate Clip"), m_actDuplicate);
    add(QStringLiteral("edit.nudge_left"), QStringLiteral("Nudge Selection Left"), m_actNudgeLeft);
    add(QStringLiteral("edit.nudge_right"), QStringLiteral("Nudge Selection Right"), m_actNudgeRight);
    add(QStringLiteral("edit.move_track_up"), QStringLiteral("Move Selection Up a Track"), m_actMoveTrackUp);
    add(QStringLiteral("edit.move_track_down"), QStringLiteral("Move Selection Down a Track"), m_actMoveTrackDown);
    add(QStringLiteral("edit.insert"), QStringLiteral("Insert Bin Clip at Playhead"), m_actInsert);
    add(QStringLiteral("edit.overwrite"), QStringLiteral("Overwrite Track with Bin Clip"), m_actOverwrite);
    add(QStringLiteral("source.mark_in"), QStringLiteral("Mark Source In"), m_actMarkIn);
    add(QStringLiteral("source.mark_out"), QStringLiteral("Mark Source Out"), m_actMarkOut);
    add(QStringLiteral("source.clear_range"), QStringLiteral("Clear Source In/Out"), m_actClearRange);
    add(QStringLiteral("edit.add_title"), QStringLiteral("Add Title at Playhead"), m_actAddTitle);
    add(QStringLiteral("edit.edit_title"), QStringLiteral("Edit Title…"), m_actEditTitle);
    add(QStringLiteral("edit.command_palette"), QStringLiteral("Command Palette…"), m_actPalette);
    add(QStringLiteral("edit.shortcuts"), QStringLiteral("Keyboard Shortcuts…"), m_actShortcuts);
    add(QStringLiteral("timeline.add_marker"), QStringLiteral("Add Marker at Playhead"), m_actAddMarker);
    add(QStringLiteral("timeline.remove_marker"), QStringLiteral("Remove Marker at Playhead"), m_actRemoveMarker);
    add(QStringLiteral("timeline.set_zone"), QStringLiteral("Set Zone from Playhead"), findAction(QStringLiteral("&Timeline"), QStringLiteral("Set &Zone")));
    add(QStringLiteral("timeline.clear_zone"), QStringLiteral("Clear Zone"), findAction(QStringLiteral("&Timeline"), QStringLiteral("&Clear Zone")));
    add(QStringLiteral("timeline.add_video_track"), QStringLiteral("Add Video Track"), findAction(QStringLiteral("&Timeline"), QStringLiteral("Add &Video Track")));
    add(QStringLiteral("timeline.add_audio_track"), QStringLiteral("Add Audio Track"), findAction(QStringLiteral("&Timeline"), QStringLiteral("Add &Audio Track")));
    add(QStringLiteral("timeline.remove_track"), QStringLiteral("Remove Active Track"), findAction(QStringLiteral("&Timeline"), QStringLiteral("Remove &Active Track")));
    add(QStringLiteral("timeline.snap"), QStringLiteral("Toggle Snapping"), m_actSnap);
    add(QStringLiteral("timeline.jl_cut"), QStringLiteral("Roll Audio Cut (J/L Cut)."), m_actJlCut);
    add(QStringLiteral("timeline.zoom_in"), QStringLiteral("Zoom In"), findAction(QStringLiteral("&Timeline"), QStringLiteral("Zoom &In")));
    add(QStringLiteral("timeline.zoom_out"), QStringLiteral("Zoom Out"), findAction(QStringLiteral("&Timeline"), QStringLiteral("Zoom &Out")));
    add(QStringLiteral("timeline.zoom_fit"), QStringLiteral("Zoom to Fit"), findAction(QStringLiteral("&Timeline"), QStringLiteral("Zoom to &Fit")));
    add(QStringLiteral("timeline.follow_playhead"), QStringLiteral("Follow Playhead"), m_actFollowPlayhead);
    add(QStringLiteral("timeline.play"), QStringLiteral("Play / Pause"), m_actPlay);
    add(QStringLiteral("timeline.use_proxies"), QStringLiteral("Use Proxies for Preview"), m_actUseProxies);
    add(QStringLiteral("timeline.prev_frame"), QStringLiteral("Previous Frame"), findAction(QStringLiteral("&Timeline"), QStringLiteral("Previous Frame")));
    add(QStringLiteral("timeline.next_frame"), QStringLiteral("Next Frame"), findAction(QStringLiteral("&Timeline"), QStringLiteral("Next Frame")));
    add(QStringLiteral("timeline.prev_marker"), QStringLiteral("Previous Marker"), findAction(QStringLiteral("&Timeline"), QStringLiteral("Previous Marker")));
    add(QStringLiteral("timeline.next_marker"), QStringLiteral("Next Marker"), findAction(QStringLiteral("&Timeline"), QStringLiteral("Next Marker")));
    add(QStringLiteral("library.toggle_favorite"), QStringLiteral("Toggle Favorite"), m_actToggleFavorite);
    add(QStringLiteral("library.edit_keywords"), QStringLiteral("Edit Keywords..."), m_actEditKeywords);
    add(QStringLiteral("effects.add"), QStringLiteral("Add Effect…"), m_actAddEffect);
    add(QStringLiteral("effects.edit"), QStringLiteral("Edit Effect…"), m_actEditEffect);
    add(QStringLiteral("effects.remove"), QStringLiteral("Remove Effect"), m_actRemoveEffect);
    add(QStringLiteral("effects.add_transition"), QStringLiteral("Add Transition."), m_actAddTransition);
    add(QStringLiteral("view.dark_theme"), QStringLiteral("Toggle Dark Theme"), m_actTheme);
    add(QStringLiteral("view.focus_library"), QStringLiteral("Focus Library"), m_actFocusLibrary);
    add(QStringLiteral("view.focus_viewer"), QStringLiteral("Focus Viewer"), m_actFocusViewer);
    add(QStringLiteral("view.focus_timeline"), QStringLiteral("Focus Timeline"), m_actFocusTimeline);
    add(QStringLiteral("view.focus_inspector"), QStringLiteral("Focus Inspector"), m_actFocusInspector);
    add(QStringLiteral("view.focus_timecode"), QStringLiteral("Go to Timecode"), m_actFocusTimecode);
}

void MainWindow::applyShortcutOverrides() {
    QSettings settings;
    settings.beginGroup(QStringLiteral("shortcuts"));
    for (const QString &id : settings.childKeys()) {
        const QString text = settings.value(id).toString();
        for (const CommandEntry &command : m_commands) {
            if (command.id == id && command.action) {
                command.action->setShortcut(
                    text.isEmpty() ? QKeySequence() : QKeySequence::fromString(text, QKeySequence::PortableText));
            }
        }
    }
    settings.endGroup();
}

void MainWindow::applyShortcutOverridesMap(const QHash<QString, QString> &overrides) {
    QSettings settings;
    settings.beginGroup(QStringLiteral("shortcuts"));
    for (auto it = overrides.constBegin(); it != overrides.constEnd(); ++it) {
        const QString text = it.value();
        settings.setValue(it.key(), text);
        for (const CommandEntry &command : m_commands) {
            if (command.id == it.key() && command.action) {
                command.action->setShortcut(
                    text.isEmpty() ? QKeySequence() : QKeySequence::fromString(text, QKeySequence::PortableText));
            }
        }
    }
    settings.endGroup();
    settings.sync();
}

void MainWindow::openCommandPalette() {
    CommandPaletteDialog dialog(m_commands, this);
    // Recent commands float to the top with an empty filter, so Enter repeats
    // the last command; typing still searches the full list.
    dialog.setRecentIds(m_recentCommands);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    const QString id = dialog.selectedId();
    if (QAction *action = dialog.selectedAction()) {
        recordRecentCommand(id);
        action->trigger();
    }
}

void MainWindow::recordRecentCommand(const QString &id) {
    if (id.isEmpty()) {
        return;
    }
    m_recentCommands.removeAll(id);
    m_recentCommands.prepend(id);
    while (m_recentCommands.size() > 8) {
        m_recentCommands.removeLast();
    }
    QSettings().setValue(QStringLiteral("commands/recent"), m_recentCommands);
}

QString MainWindow::importDir(const QString &type) const {
    const QString saved = QSettings()
                              .value(QStringLiteral("import/%1Dir").arg(type))
                              .toString();
    if (!saved.isEmpty() && QDir(saved).exists()) {
        return saved;
    }
    if (!m_session.sessionDir().isEmpty()) {
        return m_session.sessionDir();
    }
    return QString();
}

void MainWindow::rememberImportDir(const QString &type, const QString &fileOrDir) {
    if (type.isEmpty() || fileOrDir.trimmed().isEmpty()) {
        return;
    }
    const QFileInfo info(fileOrDir.trimmed());
    const QString dir = info.isDir() ? info.absoluteFilePath() : info.absolutePath();
    if (!dir.isEmpty() && QDir(dir).exists()) {
        QSettings().setValue(QStringLiteral("import/%1Dir").arg(type), QDir::cleanPath(dir));
    }
}

void MainWindow::openShortcutsDialog() {
    ShortcutsDialog dialog(m_commands, this);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    const QHash<QString, QString> overrides = dialog.overrides();
    if (overrides.isEmpty()) {
        return;
    }
    applyShortcutOverridesMap(overrides);
    statusBar()->showMessage(QStringLiteral("Shortcuts updated (%1 changed)").arg(overrides.size()), 4000);
}

void MainWindow::applyDensity(bool compact) {
    const QList<QLayout *> layouts = findChildren<QLayout *>();
    for (QLayout *layout : layouts) {
        if (!layout || !layout->property("panelLayout").toBool()) {
            continue;
        }
        const int comfortable = layout->property("panelComfortable").toInt();
        const int base = comfortable > 0 ? comfortable : 8;
        const int margin = compact ? qMax(3, base - 3) : base;
        layout->setContentsMargins(margin, margin, margin, margin);
    }
    if (m_timeline) {
        m_timeline->setCompactDensity(compact);
    }
    update();
}

void MainWindow::applyThemeAppearance(bool dark, bool compact, const QString &persistPreference) {
    m_themeDark = dark;
    if (auto *app = qobject_cast<QApplication *>(QCoreApplication::instance())) {
        Theme::apply(*app, dark, compact);
    }
    if (!persistPreference.isEmpty()) {
        QSettings settings;
        settings.setValue(QStringLiteral("ui/theme"), persistPreference);
        settings.setValue(QStringLiteral("ui/density"),
                          compact ? QStringLiteral("compact") : QStringLiteral("comfortable"));
    }
    if (m_actTheme) {
        const QSignalBlocker blocker(m_actTheme);
        m_actTheme->setChecked(dark);
    }
    applyDensity(compact);
    if (m_timeline) {
        m_timeline->update();
    }
    if (m_preview) {
        m_preview->update();
    }
    if (m_sourcePreview) {
        m_sourcePreview->update();
    }
    if (m_audioMeter) {
        m_audioMeter->update();
    }
    if (m_bin) {
        m_bin->viewport()->update();
    }
    if (m_titleBar) {
        m_titleBar->update();
    }
    if (m_toolBar) {
        m_toolBar->update();
    }
    update();
}

void MainWindow::setThemeDark(bool dark) {
    applyThemeAppearance(dark, Theme::compactDensity(), dark ? QStringLiteral("dark")
                                                             : QStringLiteral("light"));
    statusBar()->showMessage(dark ? QStringLiteral("Dark theme") : QStringLiteral("Light theme"), 2500);
}

void MainWindow::toggleTheme() {
    setThemeDark(!m_themeDark);
}

// ---------------------------------------------------------------------------
// Shell QoL: window layout, panel focus, shortcut overlay, toast, drops

void MainWindow::saveWindowLayout() {
    QSettings settings;
    settings.setValue(QStringLiteral("layout/windowGeometry"), saveGeometry());
    settings.setValue(QStringLiteral("layout/windowState"), saveState());
    if (m_inspectorTabs) {
        settings.setValue(QStringLiteral("layout/inspectorTab"), m_inspectorTabs->currentIndex());
    }
    settings.sync();
}

bool MainWindow::restoreWindowLayout() {
    QSettings settings;
    const QByteArray geometry = settings.value(QStringLiteral("layout/windowGeometry")).toByteArray();
    if (geometry.isEmpty()) {
        return false;
    }
    if (!restoreGeometry(geometry)) {
        return false;
    }
    const QByteArray state = settings.value(QStringLiteral("layout/windowState")).toByteArray();
    if (!state.isEmpty()) {
        restoreState(state);
    }
    const int tab = settings.value(QStringLiteral("layout/inspectorTab"), -1).toInt();
    if (m_inspectorTabs && tab >= 0 && tab < m_inspectorTabs->count()) {
        m_inspectorTabs->setCurrentIndex(tab);
    }
    return true;
}

QWidget *MainWindow::panelForWidget(QWidget *widget) const {
    if (!widget) {
        return nullptr;
    }
    if (m_libraryPanel && (widget == m_libraryPanel || m_libraryPanel->isAncestorOf(widget))) {
        return m_libraryPanel;
    }
    if (m_viewerPanel && (widget == m_viewerPanel || m_viewerPanel->isAncestorOf(widget))) {
        return m_viewerPanel;
    }
    if (m_timelineHost && (widget == m_timelineHost || m_timelineHost->isAncestorOf(widget))) {
        return m_timelineHost;
    }
    if (m_inspectorTabs && (widget == m_inspectorTabs || m_inspectorTabs->isAncestorOf(widget))) {
        return m_inspectorTabs;
    }
    return nullptr;
}

void MainWindow::focusPanel(const QString &panel) {
    const QString key = panel.trimmed().toLower();
    const QVector<QPair<QWidget *, bool>> panels{
        {m_libraryPanel, key == QStringLiteral("library")},
        {m_viewerPanel, key == QStringLiteral("viewer")},
        {m_timelineHost, key == QStringLiteral("timeline")},
        {static_cast<QWidget *>(m_inspectorTabs), key == QStringLiteral("inspector")},
    };
    if (key == QStringLiteral("none")) {
        for (const auto &entry : panels) {
            QWidget *widget = entry.first;
            if (!widget || !widget->property("panelFocus").toBool()) {
                continue;
            }
            widget->setProperty("panelFocus", false);
            widget->style()->unpolish(widget);
            widget->style()->polish(widget);
            widget->update();
        }
        return;
    }
    QWidget *target = nullptr;
    QString dockName;
    if (key == QStringLiteral("library")) {
        target = m_bin;
        dockName = QStringLiteral("binDock");
    } else if (key == QStringLiteral("viewer")) {
        target = activeViewer();
    } else if (key == QStringLiteral("timeline")) {
        target = m_timeline;
        dockName = QStringLiteral("timelineDock");
    } else if (key == QStringLiteral("inspector")) {
        target = m_inspectorTabs;
        dockName = QStringLiteral("inspectorDock");
    }
    if (!target) {
        return;
    }
    if (!dockName.isEmpty()) {
        if (auto *dock = findChild<QDockWidget *>(dockName)) {
            dock->show();
            dock->raise();
        }
    }
    for (const auto &entry : panels) {
        QWidget *widget = entry.first;
        if (!widget) {
            continue;
        }
        const bool on = entry.second;
        if (widget->property("panelFocus").toBool() == on) {
            continue;
        }
        widget->setProperty("panelFocus", on);
        widget->style()->unpolish(widget);
        widget->style()->polish(widget);
        widget->update();
    }
    target->setFocus(Qt::ShortcutFocusReason);
}

void MainWindow::showPanelShortcutOverlay() {
    if (!m_shortcutOverlay || !m_shortcutOverlayTitle || !m_shortcutOverlayList) {
        return;
    }
    const QWidget *panel = panelForWidget(QApplication::focusWidget());
    QString key = QStringLiteral("timeline");
    QString title = QStringLiteral("Timeline shortcuts");
    if (panel && panel == m_libraryPanel) {
        key = QStringLiteral("library");
        title = QStringLiteral("Library shortcuts");
    } else if (panel && panel == m_viewerPanel) {
        key = QStringLiteral("viewer");
        title = QStringLiteral("Viewer shortcuts");
    } else if (panel && panel == m_inspectorTabs) {
        key = QStringLiteral("inspector");
        title = QStringLiteral("Inspector shortcuts");
    }
    QStringList wanted;
    if (key == QStringLiteral("library")) {
        wanted << QStringLiteral("library.") << QStringLiteral("file.import_media")
               << QStringLiteral("edit.insert") << QStringLiteral("edit.overwrite");
    } else if (key == QStringLiteral("viewer")) {
        wanted << QStringLiteral("timeline.play") << QStringLiteral("timeline.prev_frame")
               << QStringLiteral("timeline.next_frame") << QStringLiteral("source.")
               << QStringLiteral("file.snapshot");
    } else if (key == QStringLiteral("inspector")) {
        wanted << QStringLiteral("effects.") << QStringLiteral("file.render")
               << QStringLiteral("file.snapshot") << QStringLiteral("file.project_settings");
    } else {
        wanted << QStringLiteral("timeline.") << QStringLiteral("edit.");
    }
    QStringList lines;
    for (const CommandEntry &command : m_commands) {
        if (!command.action || !command.action->isEnabled()) {
            continue;
        }
        bool matches = false;
        for (const QString &prefix : wanted) {
            if (command.id.startsWith(prefix)) {
                matches = true;
                break;
            }
        }
        if (!matches) {
            continue;
        }
        const QString shortcut = command.action->shortcut().toString(QKeySequence::NativeText);
        if (shortcut.isEmpty()) {
            continue;
        }
        lines << QStringLiteral("%1    %2").arg(command.title, shortcut);
    }
    if (lines.isEmpty()) {
        lines << QStringLiteral("No shortcuts registered for this panel");
    }
    lines << QString() << QStringLiteral("Press any key to close");
    m_shortcutOverlayTitle->setText(title);
    m_shortcutOverlayList->setText(lines.join(QLatin1Char('\n')));
    const QRect area = centralWidget() ? centralWidget()->geometry() : rect();
    const QSize hint = m_shortcutOverlay->sizeHint();
    const int width = qBound(340, hint.width(), qMax(340, area.width() - 80));
    const int height = qMin(hint.height(), qMax(140, area.height() - 60));
    m_shortcutOverlay->setGeometry(area.center().x() - width / 2, area.top() + 48, width, height);
    m_shortcutOverlay->raise();
    m_shortcutOverlay->show();
}

void MainWindow::hidePanelShortcutOverlay() {
    if (m_shortcutOverlay && !m_shortcutOverlay->isHidden()) {
        m_shortcutOverlay->hide();
    }
}

void MainWindow::focusTimecodeField() {
    if (!m_timecodeEdit) {
        return;
    }
    m_timecodeBeforeEdit = m_timecodeEdit->text();
    m_timecodeEdit->setFocus(Qt::ShortcutFocusReason);
    m_timecodeEdit->selectAll();
}

void MainWindow::rebuildRecentMenu() {
    if (!m_recentMenu) {
        return;
    }
    m_recentMenu->clear();
    const QList<RecentProject> recents = Launcher::loadRecents();
    int shown = 0;
    for (const RecentProject &recent : recents) {
        if (!Launcher::recentExists(recent)) {
            continue;
        }
        QString label = recent.name.trimmed();
        if (label.isEmpty()) {
            label = QFileInfo(recent.sessionDir).fileName();
        }
        QAction *action = m_recentMenu->addAction(label);
        action->setToolTip(recent.sessionDir);
        const QString dir = recent.sessionDir;
        connect(action, &QAction::triggered, this, [this, dir] {
            QString error;
            if (!openSession(dir, &error)) {
                QMessageBox::warning(this, QStringLiteral("Reopen Recent"), error);
            }
        });
        if (++shown >= 10) {
            break;
        }
    }
    if (shown == 0) {
        QAction *empty = m_recentMenu->addAction(QStringLiteral("No recent projects"));
        empty->setEnabled(false);
    }
}

void MainWindow::showToast(const QString &title, const QString &detail) {
    showToastWithAction(title, detail, QString(), QString());
}

void MainWindow::showToastWithAction(const QString &title, const QString &detail,
                                     const QString &actionText, const QString &folder) {
    if (!m_toast || !m_toastTitle || !m_toastDetail) {
        return;
    }
    m_toastActionFolder = folder;
    const bool hasAction = m_toastAction && !actionText.isEmpty();
    if (m_toastAction) {
        m_toastAction->setText(actionText);
        m_toastAction->setVisible(hasAction);
    }
    m_toastTitle->setText(title);
    m_toastDetail->setText(detail);
    m_toastDetail->setVisible(!detail.isEmpty());
    m_toast->setMinimumWidth(240);
    m_toast->adjustSize();
    const QRect area = centralWidget() ? centralWidget()->geometry() : rect();
    const QSize hint = m_toast->sizeHint();
    const int width = qMin(qMax(hint.width(), 240), qMax(240, area.width() - 48));
    m_toast->resize(width, hint.height());
    m_toast->move(area.center().x() - width / 2, area.bottom() - hint.height() - 28);
    m_toast->raise();
    m_toast->show();
    m_toastTimer.start(hasAction ? 10000 : 3200);
}

void MainWindow::announce(const QString &message) {
    if (message.isEmpty()) {
        return;
    }
    m_lastAnnouncement = message;
    ++m_announcementCount;
    QAccessibleAnnouncementEvent event(this, message);
    event.setPoliteness(QAccessible::AnnouncementPoliteness::Polite);
    QAccessible::updateAccessibility(&event);
}

QString MainWindow::closePromptText() const {
    return QStringLiteral("Save changes to \"%1\" before closing?").arg(sessionDisplayName());
}

bool MainWindow::saveQuickSnapshot(QString *savedName, QString *error) {
    if (m_session.sessionDir().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no session");
        }
        return false;
    }
    if (m_readOnly) {
        if (error) {
            *error = QStringLiteral("session is open read-only");
        }
        return false;
    }
    QString name = m_snapshotName ? m_snapshotName->text().trimmed() : QString();
    if (name.isEmpty()) {
        const QString stamp = QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss"));
        const QString base = QStringLiteral("snapshot-%1").arg(stamp);
        QStringList taken;
        for (const QJsonValue &value : m_snapshots) {
            taken << value.toObject().value(QStringLiteral("name")).toString();
        }
        name = base;
        if (taken.contains(name)) {
            for (int n = 2;; ++n) {
                const QString candidate = QStringLiteral("%1-%2").arg(base).arg(n);
                if (!taken.contains(candidate)) {
                    name = candidate;
                    break;
                }
            }
        }
    }
    QString note = m_snapshotNote ? m_snapshotNote->text().trimmed() : QString();
    if (note.isEmpty()) {
        note = QStringLiteral("Quick snapshot");
    }
    if (!createSnapshot(name, note, error)) {
        return false;
    }
    if (m_snapshotName) {
        m_snapshotName->clear();
    }
    if (m_snapshotNote) {
        m_snapshotNote->clear();
    }
    if (savedName) {
        *savedName = name;
    }
    showToast(QStringLiteral("Snapshot saved"), name);
    return true;
}

void MainWindow::updateSaveStateLabel() {
    if (!m_lblSaveState) {
        return;
    }
    if (m_session.sessionDir().isEmpty()) {
        m_lblSaveState->clear();
        m_lblSaveState->setToolTip(QString());
        return;
    }
    QStringList parts;
    if (!m_lastSaveTime.isEmpty()) {
        parts << QStringLiteral("saved %1").arg(m_lastSaveTime);
    }
    if (!m_lastAutosaveTime.isEmpty()) {
        parts << QStringLiteral("autosave %1").arg(m_lastAutosaveTime);
    }
    m_lblSaveState->setText(parts.isEmpty() ? QStringLiteral("not saved yet")
                                            : parts.join(QStringLiteral("   ")));
    QString tip = m_savedPath.isEmpty()
        ? QStringLiteral("No project file saved yet")
        : QStringLiteral("Last save: %1  (%2)").arg(m_lastSaveTime, m_savedPath);
    if (!m_lastAutosaveTime.isEmpty()) {
        tip += QStringLiteral("\nLast autosave: %1").arg(m_lastAutosaveTime);
    }
    const QString autosavePath =
        QDir(m_session.sessionDir()).filePath(QStringLiteral("autosave.kdenlive"));
    tip += QStringLiteral("\nAutosave file: %1 (every %2 s)")
               .arg(autosavePath)
               .arg(qMax(1, m_autosaveTimer.interval() / 1000));
    m_lblSaveState->setToolTip(tip);
}

bool MainWindow::handleDroppedUrls(const QList<QUrl> &urls) {
    for (const QUrl &url : urls) {
        if (!url.isLocalFile()) {
            continue;
        }
        const QFileInfo info(url.toLocalFile());
        const QString suffix = info.suffix().toLower();
        QString error;
        if (info.isFile() && suffix == QLatin1String("kdenlive")) {
            if (!openProject(info.absoluteFilePath(), &error)) {
                statusBar()->showMessage(QStringLiteral("Open Project failed: %1").arg(error), 7000);
                return false;
            }
            return true;
        }
        if (info.isFile() && suffix == QLatin1String("widearchive")) {
            if (!restoreProjectArchive(info.absoluteFilePath(), &error)) {
                statusBar()->showMessage(QStringLiteral("Restore Archive failed: %1").arg(error), 7000);
                return false;
            }
            return true;
        }
        if (info.isDir()) {
            const QDir dir(info.absoluteFilePath());
            const bool sessionDir = QFileInfo::exists(dir.filePath(QStringLiteral("session.json")));
            const QStringList projects = dir.entryList({QStringLiteral("*.kdenlive")}, QDir::Files, QDir::Name);
            bool ok = false;
            if (sessionDir) {
                ok = openSession(dir.absolutePath(), &error);
            } else if (!projects.isEmpty()) {
                ok = openProject(dir.filePath(projects.first()), &error);
            } else {
                continue;
            }
            if (!ok) {
                statusBar()->showMessage(QStringLiteral("Open failed: %1").arg(error), 7000);
                return false;
            }
            return true;
        }
    }
    statusBar()->showMessage(
        QStringLiteral("Drop a .kdenlive project, a session folder or a .widearchive file."), 5000);
    return false;
}

void MainWindow::dragEnterEvent(QDragEnterEvent *event) {
    if (!event->mimeData() || !event->mimeData()->hasUrls()) {
        return;
    }
    for (const QUrl &url : event->mimeData()->urls()) {
        if (!url.isLocalFile()) {
            continue;
        }
        const QFileInfo info(url.toLocalFile());
        if (info.isFile() && info.suffix().compare(QLatin1String("kdenlive"), Qt::CaseInsensitive) == 0) {
            event->acceptProposedAction();
            return;
        }
    }
}

void MainWindow::dropEvent(QDropEvent *event) {
    if (!event->mimeData() || !event->mimeData()->hasUrls()) {
        return;
    }
    QString project;
    for (const QUrl &url : event->mimeData()->urls()) {
        if (!url.isLocalFile()) {
            continue;
        }
        const QFileInfo info(url.toLocalFile());
        if (info.isFile() && info.suffix().compare(QLatin1String("kdenlive"), Qt::CaseInsensitive) == 0) {
            project = info.absoluteFilePath();
            break;
        }
    }
    if (project.isEmpty()) {
        return;
    }
    event->acceptProposedAction();
    // Open after the drop event returns so the drag source is not blocked.
    QTimer::singleShot(0, this, [this, project] {
        QString error;
        if (!openProject(project, &error)) {
            QMessageBox::warning(this, QStringLiteral("Open Project"), error);
        }
    });
}

QJsonObject MainWindow::fetchRecovery() {
    if (m_session.sessionDir().isEmpty()) {
        return QJsonObject();
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("session.recovery"));
    return reply.ok ? reply.result.toObject() : QJsonObject();
}

bool MainWindow::recoverSession(QString *error) {
    if (m_session.sessionDir().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no session");
        }
        return false;
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("session.recover"));
    if (!reply.ok) {
        if (error) {
            *error = reply.error;
        }
        return false;
    }
    const QJsonObject result = reply.result.toObject();
    const QString archived = result.value(QStringLiteral("autosave_archived")).toString();
    if (!archived.isEmpty()) {
        m_recoveredArchive = QFileInfo(archived).fileName();
        statusBar()->showMessage(
            QStringLiteral("Session recovered; archived autosave %1 (reopen it from Snapshots > ARCHIVED BACKUPS & AUTOSAVES)")
                .arg(m_recoveredArchive),
            7000);
    } else {
        m_recoveredArchive.clear();
        statusBar()->showMessage(QStringLiteral("Session recovered"), 4000);
    }
    m_recovery = fetchRecovery();
    refreshSnapshots();
    refreshBackups();
    if (!m_recoveredArchive.isEmpty()) {
        showInspectorTab(QStringLiteral("Snapshots"));
    }
    refreshAll(true);
    return true;
}

bool MainWindow::createSnapshot(const QString &name, const QString &note, QString *error) {
    if (m_session.sessionDir().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no session");
        }
        return false;
    }
    if (m_readOnly) {
        if (error) {
            *error = QStringLiteral("session is open read-only");
        }
        return false;
    }
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("snapshot.create"),
        QJsonObject{{QStringLiteral("name"), name}, {QStringLiteral("note"), note}});
    if (!reply.ok) {
        if (error) {
            *error = reply.error;
        }
        refreshSnapshots();
        return false;
    }
    refreshSnapshots();
    refreshBackups();
    statusBar()->showMessage(QStringLiteral("Saved snapshot \"%1\"").arg(name), 4000);
    return true;
}

bool MainWindow::restoreSnapshot(const QString &id, QString *error) {
    if (m_session.sessionDir().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no session");
        }
        return false;
    }
    const QString sessionsRoot = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation)
        + QStringLiteral("/sessions");
    QDir().mkpath(sessionsRoot);
    const QString stamp = QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss"));
    const QString outDir = sessionsRoot + QStringLiteral("/restore-%1-%2").arg(id, stamp);
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("snapshot.restore"),
        QJsonObject{{QStringLiteral("id"), id}, {QStringLiteral("out"), outDir}});
    if (!reply.ok) {
        if (error) {
            *error = reply.error;
        }
        return false;
    }
    QString openError;
    if (!openSession(outDir, &openError)) {
        if (error) {
            *error = openError;
        }
        return false;
    }
    statusBar()->showMessage(QStringLiteral("Restored snapshot %1 as a new session").arg(id), 5000);
    return true;
}

bool MainWindow::restoreBackup(const QString &name, QString *error) {
    if (m_session.sessionDir().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no session");
        }
        return false;
    }
    if (name.trimmed().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no archived backup selected");
        }
        return false;
    }
    const QString sessionsRoot = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation)
        + QStringLiteral("/sessions");
    QDir().mkpath(sessionsRoot);
    const QString stamp = QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss"));
    QString outDir = sessionsRoot + QStringLiteral("/restore-backup-%1").arg(stamp);
    for (int n = 2; QDir(outDir).exists(); ++n) {
        outDir = sessionsRoot + QStringLiteral("/restore-backup-%1-%2").arg(stamp).arg(n);
    }
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("backup.restore"),
        QJsonObject{{QStringLiteral("name"), name}, {QStringLiteral("out"), outDir}});
    if (!reply.ok) {
        if (error) {
            *error = reply.error;
        }
        return false;
    }
    QString openError;
    if (!openSession(outDir, &openError)) {
        if (error) {
            *error = openError;
        }
        return false;
    }
    statusBar()->showMessage(
        QStringLiteral("Reopened archived backup %1 as a new session").arg(name), 5000);
    return true;
}

QJsonObject MainWindow::exportProjectArchive(const QString &outPath, QString *error) {
    if (m_session.sessionDir().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no session");
        }
        return QJsonObject();
    }
    if (outPath.trimmed().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no project archive output path");
        }
        return QJsonObject();
    }
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("project.archive"),
        QJsonObject{{QStringLiteral("out"), outPath}});
    if (!reply.ok) {
        if (error) {
            *error = reply.error;
        }
        return QJsonObject();
    }
    return reply.result.toObject();
}

bool MainWindow::restoreProjectArchive(const QString &archivePath, QString *error) {
    if (archivePath.trimmed().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no project archive selected");
        }
        return false;
    }
    const QString sessionsRoot = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation)
        + QStringLiteral("/sessions");
    QDir().mkpath(sessionsRoot);
    const QString stamp = QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss"));
    QString outDir = sessionsRoot + QStringLiteral("/restore-archive-%1").arg(stamp);
    for (int n = 2; QDir(outDir).exists(); ++n) {
        outDir = sessionsRoot + QStringLiteral("/restore-archive-%1-%2").arg(stamp).arg(n);
    }
    if (m_session.sessionDir().isEmpty()) {
        if (!SessionHost::restoreArchive(m_widevideoExe, archivePath, outDir, error)) {
            return false;
        }
    } else {
        const RpcReply reply = m_session.rpc().call(
            QStringLiteral("project.restore"),
            QJsonObject{{QStringLiteral("path"), archivePath}, {QStringLiteral("out"), outDir}});
        if (!reply.ok) {
            if (error) {
                *error = reply.error;
            }
            return false;
        }
    }
    QString openError;
    if (!openSession(outDir, &openError)) {
        if (error) {
            *error = openError;
        }
        return false;
    }
    statusBar()->showMessage(
        QStringLiteral("Restored project archive %1 as a new session")
            .arg(QFileInfo(archivePath).fileName()),
        5000);
    return true;
}

void MainWindow::createSnapshotInteractive() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString name = m_snapshotName ? m_snapshotName->text().trimmed() : QString();
    const QString note = m_snapshotNote ? m_snapshotNote->text().trimmed() : QString();
    if (name.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Type a snapshot name first"), 4000);
        showInspectorTab(QStringLiteral("Snapshots"));
        if (m_snapshotName) {
            m_snapshotName->setFocus();
        }
        return;
    }
    QString error;
    if (!createSnapshot(name, note, &error)) {
        QMessageBox::warning(this, QStringLiteral("Save Snapshot"), error);
        return;
    }
    if (m_snapshotNote) {
        m_snapshotNote->clear();
    }
}

void MainWindow::restoreSnapshotInteractive() {
    const QListWidgetItem *item = m_snapshotsList ? m_snapshotsList->currentItem() : nullptr;
    if (!item || m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString id = item->data(Qt::UserRole).toString();
    if (id.isEmpty()) {
        return;
    }
    const QMessageBox::StandardButton answer = QMessageBox::question(
        this, QStringLiteral("Restore Snapshot"),
        QStringLiteral("Restore snapshot \"%1\" as a new session copy?\n\nThe current session stays untouched.").arg(id),
        QMessageBox::Yes | QMessageBox::No, QMessageBox::Yes);
    if (answer != QMessageBox::Yes) {
        return;
    }
    QString error;
    if (!restoreSnapshot(id, &error)) {
        QMessageBox::warning(this, QStringLiteral("Restore Snapshot"), error);
    }
}

void MainWindow::restoreBackupInteractive() {
    const QListWidgetItem *item = m_backupsList ? m_backupsList->currentItem() : nullptr;
    if (!item || m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString name = item->data(Qt::UserRole).toString();
    if (name.isEmpty()) {
        return;
    }
    const QMessageBox::StandardButton answer = QMessageBox::question(
        this, QStringLiteral("Reopen Archived Copy"),
        QStringLiteral("Reopen archived backup \"%1\" as a new session copy?\n\nThe current session stays untouched.").arg(name),
        QMessageBox::Yes | QMessageBox::No, QMessageBox::Yes);
    if (answer != QMessageBox::Yes) {
        return;
    }
    QString error;
    if (!restoreBackup(name, &error)) {
        QMessageBox::warning(this, QStringLiteral("Reopen Archived Copy"), error);
    }
}

void MainWindow::exportProjectArchiveInteractive() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString suggested =
        QDir(m_session.sessionDir()).filePath(QStringLiteral("project.widearchive"));
    const QString path = QFileDialog::getSaveFileName(
        this, QStringLiteral("Export Project Archive"), suggested,
        QStringLiteral("wide.video archives (*.widearchive);;All files (*)"));
    if (path.isEmpty()) {
        return;
    }
    QString error;
    const QJsonObject result = exportProjectArchive(path, &error);
    if (result.isEmpty()) {
        QMessageBox::warning(this, QStringLiteral("Export Project Archive"), error);
        return;
    }
    const QJsonArray missing = result.value(QStringLiteral("missing_media")).toArray();
    QString message = QStringLiteral("Exported project archive (%1 media file(s), %2 bytes) to %3")
                          .arg(result.value(QStringLiteral("media")).toInt())
                          .arg(result.value(QStringLiteral("bytes")).toVariant().toLongLong())
                          .arg(result.value(QStringLiteral("archive")).toString());
    if (!missing.isEmpty()) {
        message += QStringLiteral(" (%1 missing source(s))").arg(missing.size());
    }
    statusBar()->showMessage(message, 6000);
}

void MainWindow::restoreProjectArchiveInteractive() {
    const QString path = QFileDialog::getOpenFileName(
        this, QStringLiteral("Restore Project Archive"), importDir(QStringLiteral("archive")),
        QStringLiteral("wide.video archives (*.widearchive);;All files (*)"));
    if (path.isEmpty()) {
        return;
    }
    rememberImportDir(QStringLiteral("archive"), path);
    QString error;
    if (!restoreProjectArchive(path, &error)) {
        QMessageBox::warning(this, QStringLiteral("Restore Project Archive"), error);
    }
}

void MainWindow::updateBackupButtons() {
    if (!m_btnReopenBackup) {
        return;
    }
    const QListWidgetItem *item = m_backupsList ? m_backupsList->currentItem() : nullptr;
    const bool canRestore = item && !m_session.sessionDir().isEmpty()
        && !item->data(Qt::UserRole).toString().isEmpty();
    m_btnReopenBackup->setEnabled(canRestore);
}

void MainWindow::openProjectSettings() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    SettingsDialog dialog(m_widevideoExe, m_status.value(QStringLiteral("profile")).toObject(),
                          true, this);
    dialog.setDarkTheme(m_themeDark);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    if (!dialog.widevideoPath().isEmpty()) {
        m_widevideoExe = dialog.widevideoPath();
    }
    // The theme and density are shell preferences, independent of the project
    // profile, so apply them even when the profile edit is rejected. The
    // dialog has already stored the chosen values.
    const QString preference = dialog.themePreference();
    const bool resolvedDark = Theme::resolveDark(preference);
    const bool compact = dialog.density() == QStringLiteral("compact");
    if (resolvedDark != m_themeDark || compact != Theme::compactDensity()) {
        applyThemeAppearance(resolvedDark, compact, QString());
    }
    QString error;
    if (!applyProjectProfile(dialog.profile(), &error)) {
        QMessageBox::warning(this, QStringLiteral("Settings"), error);
    }
}

bool MainWindow::applyProjectProfile(const QJsonObject &profile, QString *error) {
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_profile")},
        {QStringLiteral("profile"), profile},
    }};
    if (!commitOperations(QStringLiteral("project settings"), operations, error)) {
        return false;
    }
    const QJsonObject applied = m_status.value(QStringLiteral("profile")).toObject();
    statusBar()->showMessage(
        QStringLiteral("Project profile: %1×%2 @ %3 fps")
            .arg(applied.value(QStringLiteral("width")).toInt())
            .arg(applied.value(QStringLiteral("height")).toInt())
            .arg(projectFps(), 0, 'f', 2),
        4000);
    return true;
}

bool MainWindow::gotoTimecode(const QString &text) {
    if (m_session.sessionDir().isEmpty()) {
        return false;
    }
    const double fps = projectFps();
    int frame = 0;
    int offset = 0;
    if (Timecode::parseRelative(text, fps, &offset)) {
        // Signed offsets move relative to the playhead: +10f, -2s, +1:12.
        frame = qMax(0, m_playhead + offset);
    } else if (!Timecode::parse(text, fps, &frame)) {
        statusBar()->showMessage(
            QStringLiteral("Invalid timecode \"%1\": use HH:MM:SS:FF, +10f or -2s").arg(text.trimmed()), 5000);
        return false;
    }
    const int duration = m_status.value(QStringLiteral("duration_frames")).toInt();
    const int clamped = duration > 0 ? qBound(0, frame, duration) : qMax(0, frame);
    m_playhead = clamped;
    m_timeline->setPlayhead(clamped);
    onPlayheadChanged(clamped);
    loadPreview(clamped);
    statusBar()->showMessage(QStringLiteral("Moved playhead to %1").arg(Timecode::format(clamped, projectFps())), 2500);
    return true;
}

void MainWindow::onTimecodeEntered() {
    if (!m_timecodeEdit) {
        return;
    }
    if (gotoTimecode(m_timecodeEdit->text())) {
        m_timecodeEdit->clearFocus();
    }
    updateStatusBar();
}

void MainWindow::onMarkerMoveRequested(const QString &markerId, int frame) {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    QJsonObject marker;
    for (const QJsonValue &value : m_status.value(QStringLiteral("markers")).toArray()) {
        if (value.toObject().value(QStringLiteral("id")).toString() == markerId) {
            marker = value.toObject();
            break;
        }
    }
    if (marker.isEmpty()) {
        return;
    }
    const int oldFrame = marker.value(QStringLiteral("frame")).toInt();
    if (oldFrame == frame) {
        return;
    }
    marker.insert(QStringLiteral("frame"), frame);
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("update_marker")},
        {QStringLiteral("marker"), marker},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("move marker %1 to %2").arg(markerId).arg(frame), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Marker move rejected: %1").arg(error), 6000);
        return;
    }
    statusBar()->showMessage(QStringLiteral("Moved marker %1 to frame %2").arg(markerId).arg(frame), 4000);
}

bool MainWindow::openSession(const QString &sessionDir, QString *error) {
    m_selectedTrack.clear();
    m_selectedClip.clear();
    m_selectedClips.clear();
    m_playhead = 0;
    m_waveformCache.clear();
    m_thumbnailCache.clear();
    m_libraryProbeCache.clear();
    m_thumbnailQueue.clear();
    m_thumbnailInFlight.clear();
    ++m_thumbnailGeneration;
    m_sourceRanges.clear();
    m_sourceFrameCache.clear();
    ++m_sourceFrameToken;
    invalidatePreviewCache();
    m_previewCacheRevision = -1;
    m_stillRequestToken = 0;
    m_stillWanted = false;
    m_stillWantedFrame = -1;
    clearMeter();
    m_lastAutosaveRevision = -1;
    m_savedRevision = -1;
    m_savedPath.clear();
    m_lastSaveTime.clear();
    m_lastAutosaveTime.clear();
    m_readOnly = false;
    m_recoveredArchive.clear();
    m_queueState = QJsonObject();
    m_queueRunIds.clear();
    if (!m_session.start(m_widevideoExe, sessionDir, error)) {
        return false;
    }
    // Recovery UX: inspect the session before showing it. A prompt appears
    // only when the session really needs repair (torn journal, stale working
    // file, stale temp files, stale lock or an out-of-date autosave).
    m_recovery = fetchRecovery();
    if (needsRecoveryDialog(m_recovery)) {
        if (m_smokeMode) {
            // Headless mode never blocks on the prompt: it takes the
            // recommended "Recover" path and reports that it did.
            QString recoverError;
            if (!recoverSession(&recoverError)) {
                m_session.stop();
                if (error) {
                    *error = QStringLiteral("recovery failed: %1").arg(recoverError);
                }
                return false;
            }
            m_recoveredOnOpen = true;
        } else {
            RecoveryDialog dialog(m_recovery, this);
            dialog.exec();
            if (dialog.choice() == RecoveryDialog::Cancel) {
                m_session.stop();
                if (error) {
                    *error = QStringLiteral("cancelled");
                }
                return false;
            }
            if (dialog.choice() == RecoveryDialog::ReadOnly) {
                m_readOnly = true;
                statusBar()->showMessage(QStringLiteral("Session opened read-only — edits are disabled"), 6000);
            } else {
                QString recoverError;
                if (!recoverSession(&recoverError)) {
                    m_session.stop();
                    if (error) {
                        *error = QStringLiteral("recovery failed: %1").arg(recoverError);
                    }
                    return false;
                }
            }
        }
    }
    updateWindowTitle();
    refreshAll(true);
    m_autosaveTimer.start();
    return true;
}

void MainWindow::updateWindowTitle() {
    if (m_session.sessionDir().isEmpty()) {
        setWindowTitle(QStringLiteral("wide.video"));
        return;
    }
    QString title = m_readOnly
        ? QStringLiteral("wide.video — %1 (read-only)").arg(sessionDisplayName())
        : QStringLiteral("wide.video — %1").arg(sessionDisplayName());
    const QJsonArray jobs = m_queueState.value(QStringLiteral("jobs")).toArray();
    for (const QJsonValue &value : jobs) {
        const QJsonObject job = value.toObject();
        if (job.value(QStringLiteral("status")).toString() == QLatin1String("running")) {
            const int percent = job.value(QStringLiteral("progress")).toObject()
                                    .value(QStringLiteral("percent")).toInt(0);
            title += QStringLiteral(" — Rendering %1%").arg(percent);
            break;
        }
    }
    setWindowTitle(title);
}

bool MainWindow::autosaveNow() {
    if (m_session.sessionDir().isEmpty()) {
        return false;
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("session.autosave"));
    if (!reply.ok) {
        // Autosave is best-effort: never interrupt editing for it.
        return false;
    }
    const QJsonObject result = reply.result.toObject();
    const bool written = result.value(QStringLiteral("written")).toBool();
    if (written) {
        m_lastAutosaveRevision = result.value(QStringLiteral("revision")).toInt(-1);
        m_lastAutosaveTime = QTime::currentTime().toString(QStringLiteral("HH:mm:ss"));
        updateSaveStateLabel();
        statusBar()->showMessage(
            QStringLiteral("Autosaved revision %1").arg(result.value(QStringLiteral("revision")).toInt()),
            2500);
    }
    return written;
}

void MainWindow::showEvent(QShowEvent *event) {
    QMainWindow::showEvent(event);
    // The title bar and its traffic lights are built before the editor body
    // and sit first in the focus chain. When no content control claimed focus,
    // start on the timeline so Enter and Space cannot activate Close.
    QWidget *fw = focusWidget();
    if (m_timeline && (!fw || fw == this || fw == m_titleBar
                       || (m_titleBar && m_titleBar->isAncestorOf(fw)))) {
        m_timeline->setFocus(Qt::OtherFocusReason);
    }
}

void MainWindow::closeEvent(QCloseEvent *event) {
    hidePanelShortcutOverlay();
    if (!m_smokeMode && !m_readOnly && isDirty()) {
        QMessageBox box(this);
        box.setIcon(QMessageBox::Warning);
        box.setWindowTitle(QStringLiteral("Unsaved Changes"));
        box.setText(closePromptText());
        QPushButton *saveButton =
            box.addButton(QStringLiteral("Save"), QMessageBox::AcceptRole);
        box.addButton(QStringLiteral("Don't Save"), QMessageBox::DestructiveRole);
        QPushButton *cancelButton =
            box.addButton(QStringLiteral("Cancel"), QMessageBox::RejectRole);
        box.setDefaultButton(saveButton);
        box.setEscapeButton(cancelButton);
        box.exec();
        if (box.clickedButton() == cancelButton) {
            event->ignore();
            return;
        }
        if (box.clickedButton() == saveButton && !saveAsInteractive()) {
            event->ignore();
            return;
        }
    }
    if (isPlaying()) {
        stopPlayback();
    }
    m_queuePollTimer.stop();
    if (m_queueWorker && m_queueWorker->state() != QProcess::NotRunning) {
        m_queueWorker->kill();
        m_queueWorker->waitForFinished(1500);
    }
    m_autosaveTimer.stop();
    if (!m_smokeMode) {
        saveWindowLayout();
    }
    // Leave a crash-safety snapshot of the last committed state, then shut the
    // host down cleanly (it removes server.json and drops the session lock).
    autosaveNow();
    m_session.stop();
    QMainWindow::closeEvent(event);
    if (event->isAccepted()) {
        emit closed();
    }
}

bool MainWindow::eventFilter(QObject *watched, QEvent *event) {
    if (m_bin && watched == m_bin->viewport() && event->type() == QEvent::Resize) {
        // Rows entering the viewport after a resize need their thumbnails too;
        // let the grid finish its relayout before reading item rects.
        QTimer::singleShot(0, this, [this] { requestVisibleThumbnails(); });
    }
    if (m_bin && watched == m_bin->viewport()) {
        const auto localFiles = [](const QMimeData *mime) {
            QStringList files;
            if (!mime || !mime->hasUrls()) {
                return files;
            }
            for (const QUrl &url : mime->urls()) {
                if (!url.isLocalFile()) {
                    continue;
                }
                const QFileInfo info(url.toLocalFile());
                // A dropped .kdenlive project belongs to the window drop
                // handler, not to media import.
                if (info.isFile()
                    && info.suffix().compare(QLatin1String("kdenlive"), Qt::CaseInsensitive) != 0) {
                    files << info.absoluteFilePath();
                }
            }
            return files;
        };
        if (event->type() == QEvent::DragEnter || event->type() == QEvent::DragMove) {
            auto *drag = static_cast<QDragMoveEvent *>(event);
            if (!localFiles(drag->mimeData()).isEmpty() && !m_readOnly
                && !m_session.sessionDir().isEmpty()) {
                drag->setDropAction(Qt::CopyAction);
                drag->accept();
                return true;
            }
        } else if (event->type() == QEvent::Drop) {
            auto *drop = static_cast<QDropEvent *>(event);
            const QStringList files = localFiles(drop->mimeData());
            if (!files.isEmpty() && !m_readOnly && !m_session.sessionDir().isEmpty()) {
                drop->setDropAction(Qt::CopyAction);
                drop->accept();
                // Import after the drop event returns so the grid is not rebuilt
                // while Qt is still dispatching the drag.
                QTimer::singleShot(0, this, [this, files] {
                    if (m_readOnly || m_session.sessionDir().isEmpty()) {
                        return;
                    }
                    QString lastId;
                    QStringList imported;
                    QStringList skipped;
                    for (const QString &file : files) {
                        const QFileInfo info(file);
                        bool known = false;
                        for (const QJsonValue &value : m_status.value(QStringLiteral("sources")).toArray()) {
                            const QString resource =
                                value.toObject().value(QStringLiteral("resource")).toString();
                            if (!resource.isEmpty()
                                && QFileInfo(resource).absoluteFilePath().compare(
                                       info.absoluteFilePath(), Qt::CaseInsensitive) == 0) {
                                known = true;
                                break;
                            }
                        }
                        if (known) {
                            skipped << info.fileName();
                            continue;
                        }
                        const QString id = importMediaFile(file);
                        if (id.isEmpty()) {
                            skipped << info.fileName();
                        } else {
                            imported << info.fileName();
                            lastId = id;
                        }
                    }
                    if (!lastId.isEmpty()) {
                        refreshBin(lastId);
                    }
                    if (imported.isEmpty()) {
                        const QString message =
                            QStringLiteral("No new media imported; %1 already in the Library")
                                .arg(skipped.size());
                        statusBar()->showMessage(message, 5000);
                        announce(message);
                    } else if (skipped.isEmpty()) {
                        const QString message =
                            QStringLiteral("Imported %1 file(s) to the Library").arg(imported.size());
                        statusBar()->showMessage(message, 5000);
                        announce(message);
                    } else {
                        const QString message = QStringLiteral("Imported %1 file(s); skipped %2")
                                                    .arg(imported.size())
                                                    .arg(skipped.size());
                        statusBar()->showMessage(message, 6000);
                        announce(message);
                    }
                });
                return true;
            }
        }
    }
    // The empty Library page accepts the same media drops as the grid.
    if (m_libraryEmptyPage && watched == m_libraryEmptyPage) {
        const auto localFiles = [](const QMimeData *mime) {
            QStringList files;
            if (!mime || !mime->hasUrls()) {
                return files;
            }
            for (const QUrl &url : mime->urls()) {
                if (!url.isLocalFile()) {
                    continue;
                }
                const QFileInfo info(url.toLocalFile());
                if (info.isFile()
                    && info.suffix().compare(QLatin1String("kdenlive"), Qt::CaseInsensitive) != 0) {
                    files << info.absoluteFilePath();
                }
            }
            return files;
        };
        if (event->type() == QEvent::DragEnter || event->type() == QEvent::DragMove) {
            auto *drag = static_cast<QDragMoveEvent *>(event);
            if (!localFiles(drag->mimeData()).isEmpty() && !m_readOnly
                && !m_session.sessionDir().isEmpty()) {
                drag->setDropAction(Qt::CopyAction);
                drag->accept();
                return true;
            }
        } else if (event->type() == QEvent::Drop) {
            auto *drop = static_cast<QDropEvent *>(event);
            const QStringList files = localFiles(drop->mimeData());
            if (!files.isEmpty() && !m_readOnly && !m_session.sessionDir().isEmpty()) {
                drop->setDropAction(Qt::CopyAction);
                drop->accept();
                QTimer::singleShot(0, this, [this, files] {
                    if (m_readOnly || m_session.sessionDir().isEmpty()) {
                        return;
                    }
                    QString lastId;
                    QStringList imported;
                    QStringList skipped;
                    for (const QString &file : files) {
                        const QFileInfo info(file);
                        bool known = false;
                        for (const QJsonValue &value : m_status.value(QStringLiteral("sources")).toArray()) {
                            const QString resource =
                                value.toObject().value(QStringLiteral("resource")).toString();
                            if (!resource.isEmpty()
                                && QFileInfo(resource).absoluteFilePath().compare(
                                       info.absoluteFilePath(), Qt::CaseInsensitive) == 0) {
                                known = true;
                                break;
                            }
                        }
                        if (known) {
                            skipped << info.fileName();
                            continue;
                        }
                        const QString id = importMediaFile(file);
                        if (id.isEmpty()) {
                            skipped << info.fileName();
                        } else {
                            imported << info.fileName();
                            lastId = id;
                        }
                    }
                    if (!lastId.isEmpty()) {
                        refreshBin(lastId);
                    }
                    if (imported.isEmpty()) {
                        const QString message =
                            QStringLiteral("No new media imported; %1 already in the Library")
                                .arg(skipped.size());
                        statusBar()->showMessage(message, 5000);
                        announce(message);
                    } else if (skipped.isEmpty()) {
                        const QString message =
                            QStringLiteral("Imported %1 file(s) to the Library").arg(imported.size());
                        statusBar()->showMessage(message, 5000);
                        announce(message);
                    } else {
                        const QString message = QStringLiteral("Imported %1 file(s); skipped %2")
                                                    .arg(imported.size())
                                                    .arg(skipped.size());
                        statusBar()->showMessage(message, 6000);
                        announce(message);
                    }
                });
                return true;
            }
        }
    }
    // Hovering an entry in an open preset popup previews it on the viewer.
    if (m_colorPresetViewport && watched == m_colorPresetViewport) {
        if (event->type() == QEvent::MouseMove) {
            auto *mouse = static_cast<QMouseEvent *>(event);
            const QModelIndex index = m_colorPreset->view()->indexAt(mouse->position().toPoint());
            if (index.isValid()) {
                const QString name = m_colorPreset->itemData(index.row()).toString();
                if (name == QLatin1String("custom")) {
                    clearPresetHoverPreview();
                } else {
                    previewColorPresetHover(name);
                }
            }
        } else if (event->type() == QEvent::Leave || event->type() == QEvent::Hide) {
            clearPresetHoverPreview();
        }
    }
    if (m_motionPresetViewport && watched == m_motionPresetViewport) {
        if (event->type() == QEvent::MouseMove) {
            auto *mouse = static_cast<QMouseEvent *>(event);
            const QModelIndex index = m_motionPreset->view()->indexAt(mouse->position().toPoint());
            if (index.isValid()) {
                const QString name = m_motionPreset->itemData(index.row()).toString();
                if (name == QLatin1String("custom")) {
                    clearPresetHoverPreview();
                } else {
                    previewMotionPresetHover(name);
                }
            }
        } else if (event->type() == QEvent::Leave || event->type() == QEvent::Hide) {
            clearPresetHoverPreview();
        }
    }
    if ((watched == m_preview || watched == m_sourcePreview) && event->type() == QEvent::Resize) {
        updateViewerZoomLabel();
    }
    if (watched == m_timecodeEdit && event->type() == QEvent::FocusIn) {
        m_timecodeBeforeEdit = m_timecodeEdit->text();
    }
    if (event->type() == QEvent::KeyPress) {
        auto *keyEvent = static_cast<QKeyEvent *>(event);
        if (m_shortcutOverlay && !m_shortcutOverlay->isHidden()) {
            // Any key closes the shortcut overlay.
            hidePanelShortcutOverlay();
            keyEvent->accept();
            return true;
        }
        if (watched == m_timecodeEdit && keyEvent->key() == Qt::Key_Escape) {
            if (m_timeline) {
                m_timeline->setFocus(Qt::OtherFocusReason);
            }
            keyEvent->accept();
            return true;
        }
        if (keyEvent->key() == Qt::Key_Question && !keyEvent->isAutoRepeat()
            && !QApplication::activeModalWidget()
            && !qobject_cast<QLineEdit *>(QApplication::focusWidget())
            && !qobject_cast<QAbstractSpinBox *>(QApplication::focusWidget())) {
            showPanelShortcutOverlay();
            keyEvent->accept();
            return true;
        }
    }
    if (event->type() == QEvent::KeyPress || event->type() == QEvent::KeyRelease) {
        auto *keyEvent = static_cast<QKeyEvent *>(event);
        if (keyEvent->key() == Qt::Key_Alt && !keyEvent->isAutoRepeat()) {
            if (event->type() == QEvent::KeyPress) {
                m_peekAltHeld = true;
                if (!m_peekActive && !m_peekPending && !QApplication::activeModalWidget()) {
                    m_peekPending = true;
                    m_peekTimer.start();
                }
            } else {
                m_peekAltHeld = false;
                m_peekTimer.stop();
                m_peekPending = false;
                if (m_peekActive) {
                    m_peekActive = false;
                    setViewerMode(m_peekPrevious);
                }
            }
        } else if (event->type() == QEvent::KeyPress && m_peekPending) {
            // Alt combined with another key is a shortcut, not a peek.
            m_peekPending = false;
            m_peekTimer.stop();
        }
    }
    return QMainWindow::eventFilter(watched, event);
}

bool MainWindow::nativeEvent(const QByteArray &eventType, void *message, qintptr *result) {
#ifdef Q_OS_WIN
    // A frameless Qt window has no native resize frame, so answer
    // WM_NCHITTEST for the outer few pixels with the matching HT* code. This
    // keeps edge/corner resizing (and the native resize cursor) on Windows
    // while the title bar itself stays an ordinary client-area widget.
    if (eventType == "windows_generic_MSG" || eventType == "windows_dispatcher_MSG") {
        MSG *msg = static_cast<MSG *>(message);
        if (msg && msg->message == WM_NCHITTEST && !isMaximized() && !isFullScreen()) {
            const int x = static_cast<short>(LOWORD(msg->lParam));
            const int y = static_cast<short>(HIWORD(msg->lParam));
            const QPoint local = mapFromGlobal(QPoint(x, y));
            if (local.x() >= 0 && local.y() >= 0 && local.x() < width() && local.y() < height()) {
                const int border = 6;
                const bool left = local.x() < border;
                const bool right = local.x() >= width() - border;
                const bool top = local.y() < border;
                const bool bottom = local.y() >= height() - border;
                if (top || bottom || left || right) {
                    if (top && left) {
                        *result = HTTOPLEFT;
                    } else if (top && right) {
                        *result = HTTOPRIGHT;
                    } else if (bottom && left) {
                        *result = HTBOTTOMLEFT;
                    } else if (bottom && right) {
                        *result = HTBOTTOMRIGHT;
                    } else if (left) {
                        *result = HTLEFT;
                    } else if (right) {
                        *result = HTRIGHT;
                    } else if (top) {
                        *result = HTTOP;
                    } else {
                        *result = HTBOTTOM;
                    }
                    return true;
                }
            }
        }
    }
#endif
    return QMainWindow::nativeEvent(eventType, message, result);
}

bool MainWindow::openProject(const QString &projectFile, QString *error) {
    const QString sessionsRoot = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation)
        + QStringLiteral("/sessions");
    QDir().mkpath(sessionsRoot);
    const QString stem = QFileInfo(projectFile).completeBaseName();
    const QString stamp = QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss"));
    const QString sessionDir = sessionsRoot + QStringLiteral("/%1-%2").arg(stem, stamp);
    if (!SessionHost::createSession(m_widevideoExe, projectFile, sessionDir, error)) {
        return false;
    }
    return openSession(sessionDir, error);
}

void MainWindow::refreshAll(bool reloadPreview) {
    if (m_session.sessionDir().isEmpty()) {
        updateActions();
        updateStatusBar();
        return;
    }
    // `timeline.inspect` is the session status plus the core-computed snap
    // points (clip edges, markers, zone and the playhead) the timeline uses.
    RpcReply reply = m_session.rpc().call(
        QStringLiteral("timeline.inspect"),
        QJsonObject{{QStringLiteral("playhead"), m_playhead}});
    if (!reply.ok) {
        reply = m_session.rpc().call(QStringLiteral("project.inspect"));
    }
    if (!reply.ok) {
        QTextStream(stderr) << "widevideo-shell: inspect failed: " << reply.error << "\n";
        m_preview->showMessage(QStringLiteral("Inspect failed: %1").arg(reply.error));
        statusBar()->showMessage(QStringLiteral("Inspect failed: %1").arg(reply.error), 8000);
        return;
    }
    m_status = reply.result.toObject();
    if (m_savedRevision < 0) {
        // First inspect after opening a session: baseline for unsaved changes.
        m_savedRevision = m_status.value(QStringLiteral("revision")).toInt(-1);
    }

    refreshBin(selectedSourceId());
    m_timeline->setFrameRate(projectFps());
    m_timeline->setTimeline(m_status);
    refreshWaveforms();
    refreshSnapshots();
    refreshBackups();
    m_playhead = m_timeline->playhead();
    // Drop stale selections that no longer exist after undo or edits, keep the
    // primary clip when it survived, and push the pruned set to the timeline.
    QVector<QPair<QString, QString>> keptSelection;
    for (const QPair<QString, QString> &ref : m_selectedClips) {
        if (!findClip(ref.first, ref.second).isEmpty()) {
            keptSelection.append(ref);
        }
    }
    m_selectedClips = keptSelection;
    if (!m_selectedClip.isEmpty() && findClip(m_selectedTrack, m_selectedClip).isEmpty()) {
        m_selectedTrack.clear();
        m_selectedClip.clear();
    }
    if (m_selectedClip.isEmpty() && !m_selectedClips.isEmpty()) {
        m_selectedTrack = m_selectedClips.first().first;
        m_selectedClip = m_selectedClips.first().second;
    }
    if (m_selectedClips.isEmpty() && !m_selectedClip.isEmpty()) {
        m_selectedClips.append(qMakePair(m_selectedTrack, m_selectedClip));
    }
    m_timeline->setSelection(m_selectedClips, m_selectedTrack, m_selectedClip, false);
    refreshEffects();
    refreshClipSpeed();
    refreshColorGrade();
    refreshMotion();
    refreshKeyframeEditor();
    // Any project change supersedes a hover preview; reload the committed
    // still unless the caller is about to do that itself.
    if (m_hoverPreviewActive) {
        m_hoverPreviewActive = false;
        m_hoverPreviewKey.clear();
        if (!reloadPreview && !m_realPlaying) {
            loadPreview(m_playhead);
        }
    }
    refreshTransitions();
    refreshMixer();
    refreshHistory();
    refreshApprovals();
    refreshQueue();

    // Sync the AI-mode selector (and discover the modes the host accepts).
    RpcReply ctxReply = m_session.rpc().call(QStringLiteral("session.context"));
    if (ctxReply.ok) {
        const QJsonObject ctx = ctxReply.result.toObject();
        const QSignalBlocker blocker(m_modeCombo);
        const QJsonArray modes = ctx.value(QStringLiteral("modes")).toArray();
        if (modes.size() > 0) {
            m_modeCombo->clear();
            for (const QJsonValue &mode : modes) {
                m_modeCombo->addItem(mode.toString());
            }
        } else if (m_modeCombo->count() == 0) {
            m_modeCombo->addItems({QStringLiteral("suggest_only"), QStringLiteral("co_edit"),
                                   QStringLiteral("autonomous")});
        }
        const int index = m_modeCombo->findText(ctx.value(QStringLiteral("mode")).toString());
        if (index >= 0) {
            m_modeCombo->setCurrentIndex(index);
        }
    }

    updateActions();
    updateStatusBar();
    if (reloadPreview) {
        loadPreview(m_playhead);
    }
}

void MainWindow::refreshBin(const QString &selectSourceId) {
    const QSignalBlocker blocker(m_bin);
    m_bin->clear();
    // Rows are rebuilt below; drop queued (not yet started) thumbnail jobs.
    m_thumbnailQueue.clear();
    updateLibraryProxyState();
    const QJsonArray sources = sortedSources(m_status.value(QStringLiteral("sources")).toArray());
    const QHash<QString, int> usageCounts = sourceUsageCounts();
    const double fps = projectFps();
    int selectRow = -1;
    for (const QJsonValue &value : sources) {
        const QJsonObject source = value.toObject();
        const QString id = source.value(QStringLiteral("id")).toString();
        const QString service = source.value(QStringLiteral("service")).toString();
        const QString caption = source.value(QStringLiteral("caption")).toString();
        const QString resource = source.value(QStringLiteral("resource")).toString();
        const int length = source.value(QStringLiteral("length")).toInt(0);
        const Library::Kind kind = Library::kindFor(source);
        const QString title = caption.isEmpty() ? id : caption;
        auto *item = new QListWidgetItem(title, m_bin);
        item->setData(Library::RoleSourceId, id);
        item->setData(Library::RoleKind, static_cast<int>(kind));
        item->setData(Library::RoleLength, length);
        item->setData(Library::RoleService, service);
        const QString proxyState = m_proxyBySource.value(id);
        item->setData(Library::RoleProxy, proxyState);
        item->setData(Library::RoleDurationText, Library::durationLabel(length, fps));
        const QJsonObject extra = source.value(QStringLiteral("extra")).toObject();
        const bool favorite = Library::favoriteFromExtra(extra);
        const QStringList keywords =
            Library::parseKeywords(extra.value(QStringLiteral("widevideo:keywords")).toString());
        const QString keywordText = Library::encodeKeywords(keywords);
        item->setData(Library::RoleFavorite, favorite);
        item->setData(Library::RoleKeywords, keywordText);
        item->setData(Library::RoleAdded, Library::addedFromExtra(extra));
        const int usage = usageCounts.value(id, 0);
        item->setData(Library::RoleUsageCount, usage);
        item->setData(Library::RoleSearchText,
                      QStringList({title, id, service, keywordText}).join(QLatin1Char(' ')).toLower());
        QString tip = QStringLiteral("%1\n%2 · %3\n%4").arg(id, service, Library::kindName(kind), resource);
        if (favorite) {
            tip += QStringLiteral("\nFavorite: yes");
        }
        if (!keywordText.isEmpty()) {
            tip += QStringLiteral("\nKeywords: %1").arg(keywordText);
        }
        if (length > 0) {
            tip += QStringLiteral("\n%1 frames").arg(length);
        }
        if (usage > 0) {
            tip += QStringLiteral("\nUsed on timeline: %1 clip(s)").arg(usage);
        } else {
            tip += QStringLiteral("\nNot used on the timeline");
        }
        const auto probeIt = m_libraryProbeCache.constFind(id);
        if (probeIt != m_libraryProbeCache.constEnd()) {
            const QString details = Library::detailsText(source, probeIt.value(), length, fps);
            item->setData(Library::RoleDetails, details);
            if (!probeIt.value().isEmpty()) {
                tip += QStringLiteral("\n%1").arg(details);
            }
        }
        if (proxyState == QLatin1String("proxied")) {
            tip += QStringLiteral("\nEditing proxy ready (used for preview when proxies are on)");
        } else if (proxyState == QLatin1String("stale")) {
            tip += QStringLiteral("\nEditing proxy is stale (source changed) - rebuild to refresh");
        } else if (proxyState == QLatin1String("candidate")) {
            tip += QStringLiteral("\nNo editing proxy yet");
        }
        item->setToolTip(tip);

        // Thumbnails are fetched once per source for real media files on disk;
        // generators and missing files keep the tinted placeholder. Normal
        // mode renders them on a worker thread for visible rows only (4K HEVC
        // frames take seconds each); smoke mode keeps the synchronous path.
        if (kind == Library::Video && !resource.isEmpty() && !resource.startsWith(QLatin1Char('<'))
            && QFileInfo::exists(resource)) {
            auto cached = m_thumbnailCache.constFind(id);
            if (cached != m_thumbnailCache.constEnd()) {
                if (!cached.value().isNull()) {
                    item->setData(Library::RoleThumbnail, QVariant::fromValue(cached.value()));
                }
            } else if (m_smokeMode) {
                const RpcReply reply = m_session.rpc().call(
                    QStringLiteral("media.thumbnail"),
                    QJsonObject{{QStringLiteral("source_id"), id},
                                {QStringLiteral("max_width"), 320},
                                {QStringLiteral("out"), QStringLiteral("thumbs/library-%1.png").arg(id)}});
                QImage image;
                if (reply.ok) {
                    const QString out = reply.result.toObject().value(QStringLiteral("output")).toString();
                    if (!out.isEmpty()) {
                        image = QImage(out);
                    }
                }
                m_thumbnailCache.insert(id, image);
                if (!image.isNull()) {
                    item->setData(Library::RoleThumbnail, QVariant::fromValue(image));
                }
            } else {
                item->setData(Library::RoleNeedsThumbnail, true);
            }
        }
        if (id == selectSourceId) {
            selectRow = m_bin->count() - 1;
        }
    }
    if (selectRow < 0 && m_bin->count() > 0) {
        selectRow = 0;
    }
    if (selectRow >= 0) {
        m_bin->setCurrentRow(selectRow);
    }
    applyBinFilter();
    refreshSourceViewer();
    refreshLibraryDetails();
    updateLibraryEmptyState();
    if (!m_smokeMode) {
        requestVisibleThumbnails();
        // The grid finishes laying out new items after this call returns;
        // queue whichever tiles are visible once that settles.
        QTimer::singleShot(0, this, [this] { requestVisibleThumbnails(); });
    }
}

void MainWindow::updateLibraryEmptyState() {
    if (!m_libraryStack) {
        return;
    }
    m_libraryStack->setCurrentIndex(m_bin && m_bin->count() > 0 ? 0 : 1);
}

void MainWindow::requestVisibleThumbnails() {
    if (m_smokeMode || !m_bin || m_session.sessionDir().isEmpty()) {
        return;
    }
    const QRect viewport = m_bin->viewport()->rect();
    for (int row = 0; row < m_bin->count(); ++row) {
        QListWidgetItem *item = m_bin->item(row);
        if (item->isHidden() || !item->data(Library::RoleNeedsThumbnail).toBool()) {
            continue;
        }
        const QRect rect = m_bin->visualItemRect(item);
        if (!rect.isValid() || !rect.intersects(viewport)) {
            continue;
        }
        const QString id = item->data(Library::RoleSourceId).toString();
        if (id.isEmpty() || m_thumbnailCache.contains(id) || id == m_thumbnailInFlight
            || m_thumbnailQueue.contains(id)) {
            continue;
        }
        m_thumbnailQueue.append(id);
    }
    processThumbnailQueue();
}

void MainWindow::processThumbnailQueue() {
    if (m_smokeMode || !m_thumbnailInFlight.isEmpty() || m_session.sessionDir().isEmpty()) {
        return;
    }
    while (!m_thumbnailQueue.isEmpty()) {
        const QString id = m_thumbnailQueue.takeFirst();
        if (m_thumbnailCache.contains(id)) {
            continue;
        }
        bool present = false;
        for (int row = 0; row < m_bin->count(); ++row) {
            if (m_bin->item(row)->data(Library::RoleSourceId).toString() == id) {
                present = true;
                break;
            }
        }
        if (!present) {
            continue;
        }
        m_thumbnailInFlight = id;
        const int generation = m_thumbnailGeneration;
        const QJsonObject params{
            {QStringLiteral("source_id"), id},
            {QStringLiteral("max_width"), 320},
            {QStringLiteral("out"), QStringLiteral("thumbs/library-%1.png").arg(id)},
        };
        AsyncRpc::call(m_session.sessionDir(), QStringLiteral("media.thumbnail"), params, this,
                       [this, generation, id](const RpcReply &reply) {
                           onThumbnailReady(generation, id, reply);
                       });
        return; // one worker render at a time; onThumbnailReady continues the queue
    }
}

void MainWindow::onThumbnailReady(int generation, const QString &sourceId, const RpcReply &reply) {
    if (generation != m_thumbnailGeneration) {
        return; // session changed while the thumbnail was rendering
    }
    if (m_thumbnailInFlight == sourceId) {
        m_thumbnailInFlight.clear();
    }
    QImage image;
    if (reply.ok) {
        const QString out = reply.result.toObject().value(QStringLiteral("output")).toString();
        if (!out.isEmpty()) {
            image = QImage(out);
        }
    }
    // Failed/missing frames are cached as a null image so scrolling does not
    // retry them on every refresh.
    m_thumbnailCache.insert(sourceId, image);
    if (!image.isNull()) {
        for (int row = 0; row < m_bin->count(); ++row) {
            QListWidgetItem *item = m_bin->item(row);
            if (item->data(Library::RoleSourceId).toString() == sourceId) {
                item->setData(Library::RoleThumbnail, QVariant::fromValue(image));
                item->setData(Library::RoleNeedsThumbnail, false);
                break;
            }
        }
        m_bin->viewport()->update();
    }
    processThumbnailQueue();
}

MainWindow::SourceRange MainWindow::sourceRange(const QString &sourceId) const {
    return m_sourceRanges.value(sourceId);
}

int MainWindow::sourceLength(const QString &sourceId) const {
    if (sourceId.isEmpty()) {
        return 0;
    }
    for (const QJsonValue &value : m_status.value(QStringLiteral("sources")).toArray()) {
        const QJsonObject source = value.toObject();
        if (source.value(QStringLiteral("id")).toString() == sourceId) {
            return qMax(0, source.value(QStringLiteral("length")).toInt(0));
        }
    }
    return 0;
}

void MainWindow::clipRangeForSource(const QString &sourceId, int length, int *sourceIn,
                                    int *duration) const {
    int in = 0;
    int frames = length > 0 ? qMin(length, 150) : 25;
    if (length > 0 && m_sourceRanges.contains(sourceId)) {
        const SourceRange range = m_sourceRanges.value(sourceId);
        in = qBound(0, range.in >= 0 ? range.in : 0, length - 1);
        const int end = range.out >= 0 ? qBound(in, range.out, length - 1) : length - 1;
        frames = qMin(end - in + 1, 150);
    }
    if (sourceIn) {
        *sourceIn = in;
    }
    if (duration) {
        *duration = qMax(1, frames);
    }
}

bool MainWindow::sourceMarkIn() {
    const QString sourceId = selectedSourceId();
    const int length = sourceLength(sourceId);
    if (sourceId.isEmpty() || length <= 0) {
        return false;
    }
    setViewerMode(true);
    SourceRange &range = m_sourceRanges[sourceId];
    range.frame = qBound(0, range.frame, length - 1);
    range.in = range.frame;
    if (range.out >= 0 && range.out < range.in) {
        range.out = -1;
    }
    refreshSourceViewer();
    statusBar()->showMessage(QStringLiteral("Source In at frame %1").arg(range.in), 3000);
    return true;
}

bool MainWindow::sourceMarkOut() {
    const QString sourceId = selectedSourceId();
    const int length = sourceLength(sourceId);
    if (sourceId.isEmpty() || length <= 0) {
        return false;
    }
    setViewerMode(true);
    SourceRange &range = m_sourceRanges[sourceId];
    range.frame = qBound(0, range.frame, length - 1);
    range.out = range.frame;
    if (range.in > range.out) {
        range.in = -1;
    }
    refreshSourceViewer();
    statusBar()->showMessage(QStringLiteral("Source Out at frame %1").arg(range.out), 3000);
    return true;
}

void MainWindow::clearSourceMarks() {
    const QString sourceId = selectedSourceId();
    if (sourceId.isEmpty()) {
        return;
    }
    setViewerMode(true);
    auto it = m_sourceRanges.find(sourceId);
    if (it != m_sourceRanges.end()) {
        it->in = -1;
        it->out = -1;
    }
    refreshSourceViewer();
    statusBar()->showMessage(QStringLiteral("Source In/Out cleared"), 2500);
}

void MainWindow::sourceStep(int delta) {
    const QString sourceId = selectedSourceId();
    const int length = sourceLength(sourceId);
    if (sourceId.isEmpty() || length <= 0) {
        return;
    }
    setViewerMode(true);
    SourceRange &range = m_sourceRanges[sourceId];
    range.frame = qBound(0, range.frame + delta, length - 1);
    refreshSourceViewer();
}

int MainWindow::sourceFrame() const {
    const QString sourceId = selectedSourceId();
    return sourceId.isEmpty() ? 0 : sourceRange(sourceId).frame;
}

int MainWindow::sourceIn() const {
    const QString sourceId = selectedSourceId();
    return sourceId.isEmpty() ? -1 : sourceRange(sourceId).in;
}

int MainWindow::sourceOut() const {
    const QString sourceId = selectedSourceId();
    return sourceId.isEmpty() ? -1 : sourceRange(sourceId).out;
}

void MainWindow::setViewerMode(bool source) {
    if (!m_viewerStack) {
        return;
    }
    const bool changed = m_sourceViewerShown != source;
    if (!source && m_sourcePlaying && !m_peekActive) {
        stopSourcePlayback();
    }
    m_sourceViewerShown = source;
    m_viewerStack->setCurrentIndex(source ? 0 : 1);
    // The two header buttons are plain checkable buttons with exclusivity
    // managed here, so programmatic switches always leave exactly one active.
    if (m_btnViewerSource) {
        m_btnViewerSource->setChecked(source);
    }
    if (m_btnViewerProject) {
        m_btnViewerProject->setChecked(!source);
    }
    if (m_viewerSourceDoc) {
        m_viewerSourceDoc->setVisible(source);
    }
    if (m_viewerProjectDoc) {
        m_viewerProjectDoc->setVisible(!source);
    }
    if (source && changed) {
        refreshSourceViewer();
    }
    updateViewerZoomLabel();
}

void MainWindow::refreshSourceViewer() {
    if (!m_sourcePreview) {
        return;
    }
    // Every refresh (selection change, source step, In/Out mark) supersedes
    // any in-flight frame request.
    const int token = ++m_sourceFrameToken;
    const QListWidgetItem *item = m_bin ? m_bin->currentItem() : nullptr;
    if (!item || m_session.sessionDir().isEmpty()) {
        m_sourcePreview->setEmptyAction(QStringLiteral("Import Media"));
        m_sourcePreview->showMessage(QStringLiteral("Select a clip in the Library to preview it here"));
        refreshSourceControls();
        return;
    }
    m_sourcePreview->setEmptyAction(QString());
    const QString sourceId = item->data(Library::RoleSourceId).toString();
    const int length = qMax(0, item->data(Library::RoleLength).toInt());
    const SourceRange range = sourceRange(sourceId);
    const int frame = length > 0 ? qBound(0, range.frame, length - 1) : 0;
    const double fps = qMax(1.0, projectFps());
    const Library::Kind kind = static_cast<Library::Kind>(item->data(Library::RoleKind).toInt());
    bool shown = false;
    bool pending = false;
    // Real video files get a frame-accurate still through the host's existing
    // `media.thumbnail` (at_s = frame / fps); steps are cached per source+frame.
    // Normal mode renders on a worker thread (latest wins) so stepping through
    // 4K footage never stalls the UI; smoke mode keeps the synchronous path.
    if (kind == Library::Video && length > 0) {
        const QString key = QStringLiteral("%1|%2").arg(sourceId).arg(frame);
        auto cached = m_sourceFrameCache.constFind(key);
        QImage image;
        QString safeId;
        for (const QChar ch : sourceId) {
            safeId.append(ch.isLetterOrNumber() || ch == QLatin1Char('-') || ch == QLatin1Char('_')
                              ? ch
                              : QLatin1Char('_'));
        }
        const QJsonObject params{
            {QStringLiteral("source_id"), sourceId},
            {QStringLiteral("at_s"), static_cast<double>(frame) / fps},
            {QStringLiteral("max_width"), 640},
            {QStringLiteral("out"), QStringLiteral("preview/source-%1-%2.png").arg(safeId).arg(frame)},
        };
        if (cached != m_sourceFrameCache.constEnd()) {
            image = cached.value();
        } else if (m_smokeMode) {
            const RpcReply reply = m_session.rpc().call(QStringLiteral("media.thumbnail"), params);
            if (reply.ok) {
                const QString out = reply.result.toObject().value(QStringLiteral("output")).toString();
                if (!out.isEmpty()) {
                    image = QImage(out);
                }
            }
            if (!image.isNull()) {
                m_sourceFrameCache.insert(key, image);
            }
        } else {
            AsyncRpc::call(m_session.sessionDir(), QStringLiteral("media.thumbnail"), params, this,
                           [this, token, key, frame](const RpcReply &reply) {
                               onSourceFrameReady(token, key, frame, reply);
                           });
            pending = true;
        }
        if (!image.isNull()) {
            m_sourcePreview->showStill(image, frame);
            shown = true;
        }
    }
    if (!shown) {
        // Generators and audio-only sources keep the library placeholder (or
        // the message) but still support stepping and In/Out marks.
        const QImage thumb = qvariant_cast<QImage>(item->data(Library::RoleThumbnail));
        if (!thumb.isNull()) {
            m_sourcePreview->showStill(thumb, 0);
        } else {
            m_sourcePreview->showMessage(QStringLiteral("%1\n%2 · %3")
                                             .arg(item->text(), Library::kindName(kind), sourceId));
        }
    }
    if (pending && m_sourcePreview) {
        m_sourcePreview->setPendingMessage(QStringLiteral("Rendering source frame %1...").arg(frame));
    }
    refreshSourceControls();
}

void MainWindow::onSourceFrameReady(int token, const QString &key, int frame, const RpcReply &reply) {
    if (token != m_sourceFrameToken || !m_sourcePreview) {
        return; // superseded by a newer selection or source frame
    }
    QImage image;
    if (reply.ok) {
        const QString out = reply.result.toObject().value(QStringLiteral("output")).toString();
        if (!out.isEmpty()) {
            image = QImage(out);
        }
    }
    if (!image.isNull()) {
        m_sourceFrameCache.insert(key, image);
        m_sourcePreview->showStill(image, frame);
    } else {
        // Keep the library placeholder / item caption when the frame fails.
        const QListWidgetItem *item = m_bin ? m_bin->currentItem() : nullptr;
        const QImage thumb = item ? qvariant_cast<QImage>(item->data(Library::RoleThumbnail)) : QImage();
        if (!thumb.isNull()) {
            m_sourcePreview->showStill(thumb, 0);
        } else if (item) {
            m_sourcePreview->showMessage(QStringLiteral("%1\n%2 - %3")
                                             .arg(item->text(),
                                                  Library::kindName(static_cast<Library::Kind>(
                                                      item->data(Library::RoleKind).toInt())),
                                                  item->data(Library::RoleSourceId).toString()));
        } else {
            m_sourcePreview->showMessage(QStringLiteral("Source preview unavailable"));
        }
    }
    refreshSourceControls();
}

void MainWindow::refreshSourceControls() {
    const QListWidgetItem *item = m_bin ? m_bin->currentItem() : nullptr;
    const QString sourceId = item ? item->data(Library::RoleSourceId).toString() : QString();
    const int length = item ? qMax(0, item->data(Library::RoleLength).toInt()) : 0;
    const SourceRange range = sourceRange(sourceId);
    const bool hasSource = !sourceId.isEmpty() && length > 0;
    const bool hasMarks = hasSource && (range.in >= 0 || range.out >= 0);
    const int frame = hasSource ? qBound(0, range.frame, length - 1) : 0;
    if (m_btnSourcePrev) {
        m_btnSourcePrev->setEnabled(hasSource && frame > 0);
    }
    if (m_btnSourceNext) {
        m_btnSourceNext->setEnabled(hasSource && frame < length - 1);
    }
    if (m_btnSourceIn) {
        m_btnSourceIn->setEnabled(hasSource);
    }
    if (m_btnSourceOut) {
        m_btnSourceOut->setEnabled(hasSource);
    }
    if (m_btnSourceClear) {
        m_btnSourceClear->setEnabled(hasMarks);
    }
    if (m_actMarkIn) {
        m_actMarkIn->setEnabled(hasSource);
    }
    if (m_actMarkOut) {
        m_actMarkOut->setEnabled(hasSource);
    }
    if (m_actClearRange) {
        m_actClearRange->setEnabled(hasMarks);
    }
    if (m_viewerSourceDoc) {
        if (!hasSource) {
            setElidedLabelText(m_viewerSourceDoc,
                               sourceId.isEmpty() ? QStringLiteral("No clip selected") : sourceId);
        } else {
            const QListWidgetItem *item = m_bin ? m_bin->currentItem() : nullptr;
            setElidedLabelText(m_viewerSourceDoc, item ? item->text() : sourceId);
        }
    }
    if (m_sourceRangeLabel) {
        if (!hasSource) {
            m_sourceRangeLabel->setText(sourceId.isEmpty() ? QStringLiteral("No source selected")
                                                           : QStringLiteral("No frame range for this source"));
            m_sourceRangeLabel->setToolTip(QString());
        } else {
            const double fps = qMax(1.0, projectFps());
            QString text;
            if (hasMarks) {
                const int inFrame = qMax(0, range.in);
                const int outFrame = range.out >= 0 ? qMin(length - 1, range.out) : length - 1;
                const int frames = qMax(0, outFrame - inFrame + 1);
                text = QStringLiteral("In %1  Out %2  (%3 fr)")
                           .arg(range.in >= 0 ? Timecode::format(range.in, fps) : QStringLiteral("start"),
                                range.out >= 0 ? Timecode::format(range.out, fps) : QStringLiteral("end"))
                           .arg(frames);
            } else {
                text = QStringLiteral("Whole clip (%1 fr)").arg(length);
            }
            m_sourceRangeLabel->setText(text);
            m_sourceRangeLabel->setToolTip(
                QStringLiteral("Source frame %1 of %2  ·  %3")
                    .arg(frame)
                    .arg(length)
                    .arg(Timecode::format(frame, fps)));
        }
    }
    // Keep the Insert/Overwrite action state in sync with the selection.
    const bool canPlace = !sourceId.isEmpty() && !m_readOnly && !m_session.sessionDir().isEmpty()
        && m_status.value(QStringLiteral("duration_frames")).toInt() > 0;
    if (m_actInsert) {
        m_actInsert->setEnabled(canPlace);
    }
    if (m_actOverwrite) {
        m_actOverwrite->setEnabled(canPlace);
    }
}

void MainWindow::refreshSnapshots() {
    if (!m_snapshotsList) {
        return;
    }
    const QSignalBlocker blocker(m_snapshotsList);
    m_snapshotsList->clear();
    m_snapshots = QJsonArray();
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("snapshot.list"));
    if (!reply.ok) {
        return;
    }
    m_snapshots = reply.result.toObject().value(QStringLiteral("snapshots")).toArray();
    for (const QJsonValue &value : m_snapshots) {
        const QJsonObject snap = value.toObject();
        const QString id = snap.value(QStringLiteral("id")).toString();
        const QString name = snap.value(QStringLiteral("name")).toString(id);
        const QString note = snap.value(QStringLiteral("note")).toString();
        const qint64 bytes = static_cast<qint64>(snap.value(QStringLiteral("bytes")).toDouble());
        const QDateTime when = QDateTime::fromSecsSinceEpoch(
            static_cast<qint64>(snap.value(QStringLiteral("created_at")).toDouble()));
        QString line = QStringLiteral("%1  ·  rev %2  ·  %3 KB  ·  %4")
                           .arg(name)
                           .arg(snap.value(QStringLiteral("revision")).toInt())
                           .arg(qMax<qint64>(1, bytes / 1024))
                           .arg(when.toString(QStringLiteral("MMM d, HH:mm")));
        if (!note.isEmpty()) {
            line += QStringLiteral("  —  %1").arg(note);
        }
        auto *item = new QListWidgetItem(line, m_snapshotsList);
        item->setData(Qt::UserRole, id);
        item->setToolTip(snap.value(QStringLiteral("path")).toString());
    }
    if (m_snapshotsList->count() > 0) {
        m_snapshotsList->setCurrentRow(0);
    }
}

void MainWindow::refreshBackups() {
    if (!m_backupsList) {
        return;
    }
    m_backupsList->clear();
    if (m_session.sessionDir().isEmpty()) {
        if (m_backupNotice) {
            m_backupNotice->setVisible(false);
        }
        updateBackupButtons();
        return;
    }
    // Always re-read recovery state: autosave, saves and recovery all change it.
    m_recovery = fetchRecovery();
    const QSignalBlocker blocker(m_backupsList);
    const QJsonValue autosave = m_recovery.value(QStringLiteral("autosave"));
    if (autosave.isObject()) {
        const QJsonObject meta = autosave.toObject();
        auto *item = new QListWidgetItem(
            QStringLiteral("autosave  ·  rev %1  ·  %2")
                .arg(meta.value(QStringLiteral("revision")).toInt())
                .arg(m_recovery.value(QStringLiteral("autosave_current")).toBool()
                         ? QStringLiteral("matches current")
                         : QStringLiteral("behind journal")),
            m_backupsList);
        item->setToolTip(QStringLiteral(
            "Live crash-safety autosave (autosave.kdenlive). Recovery replays the journal, archives it and lets you reopen the archived copy here."));
    }
    QListWidgetItem *recoveredItem = nullptr;
    for (const QJsonValue &value : m_recovery.value(QStringLiteral("backups")).toArray()) {
        const QString name = value.toString();
        const bool recovered = !m_recoveredArchive.isEmpty() && name == m_recoveredArchive;
        auto *item = new QListWidgetItem(
            recovered ? QStringLiteral("%1  (recovered)").arg(name) : name, m_backupsList);
        item->setData(Qt::UserRole, name);
        item->setToolTip(QStringLiteral(
            "Archived copy kept in the session's backups folder. Double-click or use Reopen Archived Copy to open it as a new session."));
        if (recovered) {
            recoveredItem = item;
        }
    }
    if (m_backupsList->count() == 0) {
        auto *item = new QListWidgetItem(QStringLiteral("No backups yet"), m_backupsList);
        item->setFlags(Qt::NoItemFlags);
    }
    if (recoveredItem) {
        m_backupsList->setCurrentItem(recoveredItem);
    }
    if (m_backupNotice) {
        if (!m_recoveredArchive.isEmpty()) {
            m_backupNotice->setText(
                QStringLiteral("Recovery archived an older autosave as \"%1\". It is kept below; select it and choose Reopen Archived Copy to open it as a separate session.")
                    .arg(m_recoveredArchive));
            m_backupNotice->setVisible(true);
        } else {
            m_backupNotice->setVisible(false);
        }
    }
    updateBackupButtons();
}

void MainWindow::refreshWaveforms() {
    if (m_session.sessionDir().isEmpty() || !m_timeline) {
        return;
    }
    const QJsonArray sources = m_status.value(QStringLiteral("sources")).toArray();
    QHash<QString, QVector<double>> waveforms;
    for (const QJsonValue &value : sources) {
        const QJsonObject source = value.toObject();
        const QString id = source.value(QStringLiteral("id")).toString();
        const QString service = source.value(QStringLiteral("service")).toString();
        const QString resource = source.value(QStringLiteral("resource")).toString();
        if (id.isEmpty() || resource.isEmpty() || resource.startsWith(QLatin1Char('<'))
            || service == QStringLiteral("blipflash") || service == QStringLiteral("color")) {
            continue;
        }
        // The trailing comment marks generators that have no file to decode.
        const int length = source.value(QStringLiteral("length")).toInt(-1);
        const QString key = id + QLatin1Char('|') + resource + QLatin1Char('|') + QString::number(length);
        auto it = m_waveformCache.constFind(key);
        if (it == m_waveformCache.constEnd()) {
            RpcReply reply = m_session.rpc().call(
                QStringLiteral("media.peaks"),
                QJsonObject{{QStringLiteral("source_id"), id}, {QStringLiteral("buckets"), 300}});
            QVector<double> peaks;
            if (reply.ok) {
                const QJsonArray array = reply.result.toObject().value(QStringLiteral("peaks")).toArray();
                peaks.reserve(array.size());
                for (const QJsonValue &peak : array) {
                    peaks.append(peak.toDouble());
                }
            }
            it = m_waveformCache.insert(key, peaks);
        }
        if (!it->isEmpty()) {
            waveforms.insert(id, *it);
        }
    }
    m_timeline->setWaveforms(waveforms);
}

void MainWindow::chooseMedia() {
    const QString filter = QStringLiteral(
        "Media Files (*.mp4 *.mov *.mkv *.webm *.avi *.wav *.mp3 *.flac *.m4a *.ogg *.m4v *.ts);;All Files (*)");
    const QString file = QFileDialog::getOpenFileName(
        this, QStringLiteral("Import Media"), importDir(QStringLiteral("media")), filter);
    if (file.isEmpty()) {
        return;
    }
    rememberImportDir(QStringLiteral("media"), file);
    const QString id = importMediaFile(file);
    if (!id.isEmpty()) {
        refreshBin(id);
        const QString message =
            QStringLiteral("Imported %1 as %2").arg(QFileInfo(file).fileName(), id);
        statusBar()->showMessage(message, 5000);
        announce(message);
    }
}

QString MainWindow::importMediaFile(const QString &filePath) {
    if (m_session.sessionDir().isEmpty()) {
        return QString();
    }
    const QString normalized = QDir::fromNativeSeparators(filePath);
    const RpcReply probe = m_session.rpc().call(
        QStringLiteral("media.probe"), QJsonObject{{QStringLiteral("path"), normalized}});
    if (!probe.ok) {
        const QString message = QStringLiteral("Import failed: %1").arg(probe.error);
        statusBar()->showMessage(message, 8000);
        announce(message);
        return QString();
    }
    const QJsonObject info = probe.result.toObject();
    QStringList taken;
    for (const QJsonValue &value : m_status.value(QStringLiteral("sources")).toArray()) {
        taken << value.toObject().value(QStringLiteral("id")).toString();
    }
    QString id = QStringLiteral("s-import");
    for (int n = 2; taken.contains(id); ++n) {
        id = QStringLiteral("s-import-%1").arg(n);
    }
    const QString caption = QFileInfo(filePath).fileName();
    QJsonObject source{
        {QStringLiteral("id"), id},
        {QStringLiteral("service"), QStringLiteral("avformat-novalidate")},
        {QStringLiteral("resource"), normalized},
        {QStringLiteral("caption"), caption},
        {QStringLiteral("extra"),
         QJsonObject{{QStringLiteral("widevideo:added"),
                      QDateTime::currentDateTimeUtc().toString(Qt::ISODateWithMs)}}},
    };
    const int length = info.value(QStringLiteral("length_frames")).toInt(0);
    if (length > 0) {
        source.insert(QStringLiteral("length"), length);
    }
    QJsonArray operations;
    operations.append(QJsonObject{
        {QStringLiteral("op"), QStringLiteral("add_source")},
        {QStringLiteral("source"), source},
    });
    QString error;
    if (!commitOperations(QStringLiteral("import media %1").arg(caption), operations, &error)) {
        const QString message = QStringLiteral("Import failed: %1").arg(error);
        statusBar()->showMessage(message, 8000);
        announce(message);
        return QString();
    }
    return id;
}

void MainWindow::applyBinFilter() {
    const QString needle = m_binFilter->text().trimmed();
    const int kindFilter = m_libraryKind ? m_libraryKind->currentIndex() : 0;
    // 0 = All, 1 = Video, 2 = Audio, 3 = Generators (Library::Other),
    // 4 = Titles (native kdenlivetitle sources).
    const int wantedKind = kindFilter == 1 ? Library::Video
        : kindFilter == 2 ? Library::Audio
        : kindFilter == 3 ? Library::Other
        : kindFilter == 4 ? Library::Title
                          : -1;
    const bool favoritesOnly = m_libraryFavoritesOnly && m_libraryFavoritesOnly->isChecked();
    const bool unusedOnly = m_libraryUnusedOnly && m_libraryUnusedOnly->isChecked();
    const QStringList tokens = needle.split(QLatin1Char(' '), Qt::SkipEmptyParts);
    for (int row = 0; row < m_bin->count(); ++row) {
        QListWidgetItem *item = m_bin->item(row);
        const bool kindMismatch = wantedKind >= 0 && item->data(Library::RoleKind).toInt() != wantedKind;
        const bool favoriteMismatch = favoritesOnly && !item->data(Library::RoleFavorite).toBool();
        const bool usageMismatch = unusedOnly && item->data(Library::RoleUsageCount).toInt() > 0;
        bool textMismatch = false;
        if (!tokens.isEmpty()) {
            const QString haystack = item->data(Library::RoleSearchText).toString();
            for (const QString &token : tokens) {
                if (!haystack.contains(token.toLower())) {
                    textMismatch = true;
                    break;
                }
            }
        }
        item->setHidden(kindMismatch || favoriteMismatch || usageMismatch || textMismatch);
    }
    updateLibraryEmptyState();
    if (!m_smokeMode) {
        // Filtering can bring previously hidden tiles into view.
        QTimer::singleShot(0, this, [this] { requestVisibleThumbnails(); });
    }
}

QString MainWindow::selectedSourceId() const {
    const QListWidgetItem *item = m_bin->currentItem();
    return item ? item->data(Library::RoleSourceId).toString() : QString();
}

QStringList MainWindow::selectedSourceIds() const {
    QStringList ids;
    if (!m_bin) {
        return ids;
    }
    // Bin order keeps multi-selection actions deterministic regardless of the
    // order Ctrl+click selected the tiles.
    for (int row = 0; row < m_bin->count(); ++row) {
        const QListWidgetItem *item = m_bin->item(row);
        if (!item->isSelected()) {
            continue;
        }
        const QString id = item->data(Library::RoleSourceId).toString();
        if (!id.isEmpty() && !ids.contains(id)) {
            ids << id;
        }
    }
    if (ids.isEmpty()) {
        const QString current = selectedSourceId();
        if (!current.isEmpty()) {
            ids << current;
        }
    }
    return ids;
}

int MainWindow::sourceUsageCount(const QString &sourceId) const {
    if (sourceId.isEmpty()) {
        return 0;
    }
    return sourceUsageCounts().value(sourceId, 0);
}

QHash<QString, int> MainWindow::sourceUsageCounts() const {
    QHash<QString, int> counts;
    const QJsonArray tracks = m_status.value(QStringLiteral("tracks")).toArray();
    for (const QJsonValue &trackValue : tracks) {
        const QJsonArray clips = trackValue.toObject().value(QStringLiteral("clips")).toArray();
        for (const QJsonValue &clipValue : clips) {
            const QString sourceId = clipValue.toObject().value(QStringLiteral("source_id")).toString();
            if (!sourceId.isEmpty()) {
                ++counts[sourceId];
            }
        }
    }
    return counts;
}

QJsonArray MainWindow::sortedSources(const QJsonArray &sources) const {
    if (m_librarySortMode <= 0 || sources.size() < 2) {
        return sources;
    }
    struct Entry {
        QJsonObject source;
        int order = 0;
        QString title;
        QString id;
        int length = 0;
        QDateTime added;
        bool favorite = false;
        QString proxy;
    };
    QVector<Entry> entries;
    entries.reserve(sources.size());
    for (int i = 0; i < sources.size(); ++i) {
        Entry entry;
        entry.source = sources.at(i).toObject();
        entry.order = i;
        entry.id = entry.source.value(QStringLiteral("id")).toString();
        entry.title = entry.source.value(QStringLiteral("caption")).toString();
        if (entry.title.isEmpty()) {
            entry.title = entry.id;
        }
        entry.length = entry.source.value(QStringLiteral("length")).toInt(0);
        const QJsonObject extra = entry.source.value(QStringLiteral("extra")).toObject();
        entry.added = Library::addedFromExtra(extra);
        entry.favorite = Library::favoriteFromExtra(extra);
        entry.proxy = m_proxyBySource.value(entry.id);
        entries.append(entry);
    }
    const int mode = m_librarySortMode;
    std::stable_sort(entries.begin(), entries.end(), [mode](const Entry &a, const Entry &b) {
        switch (mode) {
        case 2:
            if (a.length != b.length) {
                return a.length < b.length;
            }
            break;
        case 3:
            if (a.added.isValid() != b.added.isValid()) {
                return a.added.isValid();
            }
            if (a.added.isValid() && a.added != b.added) {
                return a.added > b.added;
            }
            break;
        case 4:
            if (a.favorite != b.favorite) {
                return a.favorite;
            }
            break;
        case 5: {
            const auto rank = [](const QString &state) {
                if (state == QLatin1String("proxied")) {
                    return 0;
                }
                if (state == QLatin1String("stale")) {
                    return 1;
                }
                if (state == QLatin1String("candidate")) {
                    return 2;
                }
                return 3;
            };
            const int rankA = rank(a.proxy);
            const int rankB = rank(b.proxy);
            if (rankA != rankB) {
                return rankA < rankB;
            }
            break;
        }
        default:
            break;
        }
        const int nameCompare = QString::compare(a.title, b.title, Qt::CaseInsensitive);
        if (nameCompare != 0) {
            return nameCompare < 0;
        }
        return a.order < b.order;
    });
    QJsonArray sorted;
    for (const Entry &entry : entries) {
        sorted.append(entry.source);
    }
    return sorted;
}

void MainWindow::setLibrarySortMode(int mode) {
    m_librarySortMode = qBound(0, mode, 5);
    QSettings().setValue(QStringLiteral("library/sort"), m_librarySortMode);
    for (int i = 0; i < 6; ++i) {
        if (m_librarySortActions[i]) {
            const QSignalBlocker blocker(m_librarySortActions[i]);
            m_librarySortActions[i]->setChecked(i == m_librarySortMode);
        }
    }
    if (m_bin) {
        refreshBin(selectedSourceId());
    }
}

void MainWindow::setLibraryUnusedOnly(bool enabled) {
    if (!m_libraryUnusedOnly) {
        return;
    }
    {
        const QSignalBlocker blocker(m_libraryUnusedOnly);
        m_libraryUnusedOnly->setChecked(enabled);
    }
    applyBinFilter();
}

bool MainWindow::libraryUnusedOnly() const {
    return m_libraryUnusedOnly && m_libraryUnusedOnly->isChecked();
}

QJsonObject MainWindow::libraryProbe(const QString &sourceId) {
    if (sourceId.isEmpty() || sourceById(sourceId).isEmpty()) {
        return QJsonObject();
    }
    const auto cached = m_libraryProbeCache.constFind(sourceId);
    if (cached != m_libraryProbeCache.constEnd()) {
        return cached.value();
    }
    if (m_session.sessionDir().isEmpty()) {
        return QJsonObject();
    }
    // One ffprobe call per source: the result is cached until the session
    // changes so selecting tiles never re-probes the file.
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("media.probe"), QJsonObject{{QStringLiteral("source_id"), sourceId}});
    const QJsonObject result = reply.ok ? reply.result.toObject() : QJsonObject();
    m_libraryProbeCache.insert(sourceId, result);
    return result;
}

QString MainWindow::libraryDetailsText(const QString &sourceId) {
    const QJsonObject source = sourceById(sourceId);
    if (source.isEmpty()) {
        return QString();
    }
    const int length = source.value(QStringLiteral("length")).toInt(0);
    return Library::detailsText(source, libraryProbe(sourceId), length, projectFps());
}

void MainWindow::refreshLibraryDetails() {
    if (!m_libraryDetails || !m_bin) {
        return;
    }
    const QStringList ids = selectedSourceIds();
    if (ids.isEmpty()) {
        m_libraryDetails->setText(QStringLiteral("Select a clip to see its media details"));
        m_libraryDetails->setToolTip(QString());
        return;
    }
    const QString current = selectedSourceId();
    const QString id = ids.contains(current) ? current : ids.first();
    const QString details = libraryDetailsText(id);
    const QString text = details.isEmpty() ? QStringLiteral("No details available") : details;
    if (ids.size() > 1) {
        m_libraryDetails->setText(QStringLiteral("%1 clips selected. %2").arg(ids.size()).arg(text));
    } else {
        m_libraryDetails->setText(text);
    }
    m_libraryDetails->setToolTip(text);
    // Keep the item role and tooltip in step with the freshly probed details.
    for (int row = 0; row < m_bin->count(); ++row) {
        QListWidgetItem *item = m_bin->item(row);
        if (item->data(Library::RoleSourceId).toString() != id) {
            continue;
        }
        item->setData(Library::RoleDetails, text);
        if (!details.isEmpty() && !item->toolTip().contains(details)) {
            item->setToolTip(item->toolTip() + QStringLiteral("\n") + details);
        }
        break;
    }
}

bool MainWindow::setSourcesFavorite(const QStringList &sourceIds, bool favorite, QString *error) {
    QJsonArray operations;
    QStringList applied;
    for (const QString &sourceId : sourceIds) {
        const QJsonObject metadata = sourceMetadata(sourceId);
        if (metadata.isEmpty()) {
            continue;
        }
        QJsonArray keywordArray;
        for (const QJsonValue &value : metadata.value(QStringLiteral("keywords")).toArray()) {
            keywordArray.append(value.toString());
        }
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("set_source_metadata")},
            {QStringLiteral("source_id"), sourceId},
            {QStringLiteral("favorite"), favorite},
            {QStringLiteral("keywords"), keywordArray},
        });
        applied << sourceId;
    }
    if (operations.isEmpty()) {
        if (error) {
            *error = QStringLiteral("no such library source");
        }
        return false;
    }
    const QString label = applied.size() == 1
        ? QStringLiteral("set library metadata for %1").arg(applied.first())
        : QStringLiteral("set favorite for %1 sources").arg(applied.size());
    return commitOperations(label, operations, error);
}

bool MainWindow::setSourcesKeywords(const QStringList &sourceIds, const QStringList &keywords,
                                    QString *error) {
    QStringList normalized;
    const QString reason = Library::normalizeKeywords(keywords, &normalized);
    if (!reason.isEmpty()) {
        if (error) {
            *error = reason;
        }
        return false;
    }
    QJsonArray keywordArray;
    for (const QString &keyword : normalized) {
        keywordArray.append(keyword);
    }
    QJsonArray operations;
    QStringList applied;
    for (const QString &sourceId : sourceIds) {
        const QJsonObject metadata = sourceMetadata(sourceId);
        if (metadata.isEmpty()) {
            continue;
        }
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("set_source_metadata")},
            {QStringLiteral("source_id"), sourceId},
            {QStringLiteral("favorite"), metadata.value(QStringLiteral("favorite")).toBool()},
            {QStringLiteral("keywords"), keywordArray},
        });
        applied << sourceId;
    }
    if (operations.isEmpty()) {
        if (error) {
            *error = QStringLiteral("no such library source");
        }
        return false;
    }
    const QString label = applied.size() == 1
        ? QStringLiteral("set library keywords for %1").arg(applied.first())
        : QStringLiteral("set keywords for %1 sources").arg(applied.size());
    return commitOperations(label, operations, error);
}

bool MainWindow::removeSourcesFromBin(const QStringList &sourceIds, bool allowUsed,
                                      QString *error) {
    QStringList ids;
    for (const QString &sourceId : sourceIds) {
        if (!sourceId.isEmpty() && !sourceById(sourceId).isEmpty() && !ids.contains(sourceId)) {
            ids << sourceId;
        }
    }
    if (ids.isEmpty()) {
        if (error) {
            *error = QStringLiteral("no such library source");
        }
        return false;
    }
    // The host refuses `remove_source` while a clip still references it, so a
    // used source first needs its referencing clips lifted in the same
    // transaction. The media file on disk is never touched.
    QJsonArray operations;
    const QJsonArray tracks = m_status.value(QStringLiteral("tracks")).toArray();
    for (const QString &id : ids) {
        QJsonArray clipOps;
        for (const QJsonValue &trackValue : tracks) {
            const QJsonObject track = trackValue.toObject();
            const QString trackId = track.value(QStringLiteral("track_id")).toString().isEmpty()
                ? track.value(QStringLiteral("id")).toString()
                : track.value(QStringLiteral("track_id")).toString();
            const QJsonArray clips = track.value(QStringLiteral("clips")).toArray();
            for (const QJsonValue &clipValue : clips) {
                const QJsonObject clip = clipValue.toObject();
                if (clip.value(QStringLiteral("source_id")).toString() != id) {
                    continue;
                }
                clipOps.append(QJsonObject{
                    {QStringLiteral("op"), QStringLiteral("lift_clip")},
                    {QStringLiteral("track_id"), trackId},
                    {QStringLiteral("clip_id"), clip.value(QStringLiteral("id")).toString()},
                });
            }
        }
        if (!clipOps.isEmpty()) {
            if (!allowUsed) {
                if (error) {
                    *error = QStringLiteral("%1 is used by %2 timeline clip(s)")
                                 .arg(id)
                                 .arg(clipOps.size());
                }
                return false;
            }
            for (const QJsonValue &operation : clipOps) {
                operations.append(operation);
            }
        }
    }
    for (const QString &id : ids) {
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("remove_source")},
            {QStringLiteral("source_id"), id},
        });
    }
    const QString label = ids.size() == 1 ? QStringLiteral("remove %1 from bin").arg(ids.first())
                                          : QStringLiteral("remove %1 sources from bin").arg(ids.size());
    const bool ok = commitOperations(label, operations, error);
    if (ok) {
        for (const QString &id : ids) {
            m_libraryProbeCache.remove(id);
            m_thumbnailCache.remove(id);
            m_sourceRanges.remove(id);
            m_sourceFrameCache.remove(id);
        }
    }
    return ok;
}

void MainWindow::buildProxyForSelected(bool rebuild) {
    if (m_readOnly || m_session.sessionDir().isEmpty()) {
        return;
    }
    const QStringList ids = selectedSourceIds();
    QStringList targets;
    for (const QString &id : ids) {
        const QString state = m_proxyBySource.value(id);
        if (rebuild ? (state == QLatin1String("proxied") || state == QLatin1String("stale"))
                    : state == QLatin1String("candidate")) {
            targets << id;
        }
    }
    if (targets.isEmpty()) {
        statusBar()->showMessage(
            rebuild ? QStringLiteral("No selected clip has a proxy to rebuild")
                    : QStringLiteral("No selected clip needs a proxy built"),
            4000);
        return;
    }
    if (isPlaying()) {
        stopPlayback();
    }
    QApplication::setOverrideCursor(Qt::WaitCursor);
    int built = 0;
    int reused = 0;
    QStringList failures;
    for (const QString &id : targets) {
        QString error;
        const QJsonObject result = buildProxyForSource(id, &error, rebuild);
        if (result.isEmpty()) {
            failures << QStringLiteral("%1 (%2)").arg(id, error);
        } else if (result.value(QStringLiteral("reused")).toBool()) {
            ++reused;
        } else {
            ++built;
        }
    }
    QApplication::restoreOverrideCursor();
    refreshAll(false);
    if (!failures.isEmpty()) {
        statusBar()->showMessage(
            QStringLiteral("Proxy build failed for %1").arg(failures.join(QStringLiteral(", "))), 6000);
    } else {
        statusBar()->showMessage(
            QStringLiteral("Proxies ready: %1 built, %2 reused").arg(built).arg(reused), 5000);
    }
}

void MainWindow::deleteProxyForSelected() {
    if (m_readOnly || m_session.sessionDir().isEmpty()) {
        return;
    }
    const QStringList ids = selectedSourceIds();
    int deleted = 0;
    qint64 freedBytes = 0;
    QStringList failures;
    for (const QString &id : ids) {
        const QString state = m_proxyBySource.value(id);
        if (state != QLatin1String("proxied") && state != QLatin1String("stale")) {
            continue;
        }
        QString error;
        const QJsonObject result = deleteProxyForSource(id, &error);
        if (result.isEmpty()) {
            failures << QStringLiteral("%1 (%2)").arg(id, error);
        } else if (result.value(QStringLiteral("deleted")).toBool()) {
            ++deleted;
            freedBytes += result.value(QStringLiteral("freed_bytes")).toInteger();
        }
    }
    refreshAll(false);
    if (!failures.isEmpty()) {
        statusBar()->showMessage(
            QStringLiteral("Delete proxy failed for %1").arg(failures.join(QStringLiteral(", "))), 6000);
    } else if (deleted > 0) {
        statusBar()->showMessage(
            QStringLiteral("Deleted %1 proxy file(s) (%2 bytes freed)").arg(deleted).arg(freedBytes), 5000);
    } else {
        statusBar()->showMessage(QStringLiteral("No proxy to delete for the selected clips"), 4000);
    }
}

void MainWindow::revealSelectedInExplorer() {
    const QStringList ids = selectedSourceIds();
    const QString id = ids.isEmpty() ? QString() : (ids.contains(selectedSourceId()) ? selectedSourceId() : ids.first());
    const QString resource = sourceById(id).value(QStringLiteral("resource")).toString();
    if (id.isEmpty() || resource.isEmpty() || resource.startsWith(QLatin1Char('<'))) {
        statusBar()->showMessage(QStringLiteral("This library item has no file on disk to reveal"), 4000);
        return;
    }
    const QFileInfo info(resource);
    if (!info.exists()) {
        statusBar()->showMessage(
            QStringLiteral("Media file is missing: %1").arg(QDir::toNativeSeparators(resource)), 5000);
        return;
    }
    if (m_smokeMode) {
        statusBar()->showMessage(
            QStringLiteral("Reveal in Explorer: %1").arg(QDir::toNativeSeparators(info.absoluteFilePath())),
            3000);
        return;
    }
    QProcess::startDetached(QStringLiteral("explorer.exe"),
                            {QStringLiteral("/select,"),
                             QDir::toNativeSeparators(info.absoluteFilePath())});
}

void MainWindow::revealSelectedOnTimeline() {
    const QStringList ids = selectedSourceIds();
    const QString id = ids.isEmpty() ? QString() : (ids.contains(selectedSourceId()) ? selectedSourceId() : ids.first());
    if (id.isEmpty()) {
        return;
    }
    QString bestTrack;
    QString bestClip;
    int bestStart = -1;
    const QJsonArray tracks = m_status.value(QStringLiteral("tracks")).toArray();
    for (const QJsonValue &trackValue : tracks) {
        const QJsonObject track = trackValue.toObject();
        const QString trackId = track.value(QStringLiteral("track_id")).toString().isEmpty()
            ? track.value(QStringLiteral("id")).toString()
            : track.value(QStringLiteral("track_id")).toString();
        const QJsonArray clips = track.value(QStringLiteral("clips")).toArray();
        for (const QJsonValue &clipValue : clips) {
            const QJsonObject clip = clipValue.toObject();
            if (clip.value(QStringLiteral("source_id")).toString() != id) {
                continue;
            }
            const int start = clip.value(QStringLiteral("start")).toInt(0);
            if (bestStart < 0 || start < bestStart) {
                bestStart = start;
                bestTrack = trackId;
                bestClip = clip.value(QStringLiteral("id")).toString();
            }
        }
    }
    if (bestStart < 0 || bestTrack.isEmpty() || bestClip.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("%1 is not used on the timeline").arg(id), 3500);
        return;
    }
    if (isPlaying()) {
        stopPlayback();
    }
    selectSingleClip(bestTrack, bestClip);
    refreshEffects();
    refreshClipSpeed();
    refreshColorGrade();
    refreshMotion();
    refreshKeyframeEditor();
    updateActions();
    updateStatusBar();
    setViewerMode(false);
    m_timeline->setPlayhead(bestStart);
    onPlayheadChanged(bestStart);
    m_timeline->setFocus();
    statusBar()->showMessage(
        QStringLiteral("Revealed %1 on %2 at frame %3").arg(id, bestTrack).arg(bestStart), 4000);
}

void MainWindow::removeSelectedFromBin() {
    const QStringList ids = selectedSourceIds();
    if (ids.isEmpty()) {
        return;
    }
    if (m_readOnly || m_session.sessionDir().isEmpty()) {
        statusBar()->showMessage(QStringLiteral("The project is open read-only"), 4000);
        return;
    }
    int usedClips = 0;
    QStringList usedIds;
    for (const QString &id : ids) {
        const int count = sourceUsageCount(id);
        if (count > 0) {
            usedIds << id;
            usedClips += count;
        }
    }
    if (!usedIds.isEmpty() && !m_smokeMode) {
        QMessageBox box(this);
        box.setIcon(QMessageBox::Warning);
        box.setWindowTitle(QStringLiteral("Remove from Library"));
        box.setText(usedIds.size() == 1
                        ? QStringLiteral("%1 is used by %2 timeline clip(s).").arg(usedIds.first()).arg(usedClips)
                        : QStringLiteral("%1 Library items are used by %2 timeline clip(s).")
                              .arg(usedIds.size())
                              .arg(usedClips));
        box.setInformativeText(QStringLiteral(
            "Removing also removes those clips from the timeline. The media files stay on disk. Cancel keeps the items in the Library."));
        QPushButton *removeButton = box.addButton(QStringLiteral("Remove from Bin"), QMessageBox::DestructiveRole);
        QPushButton *keepButton = box.addButton(QStringLiteral("Keep in Library"), QMessageBox::RejectRole);
        box.setDefaultButton(keepButton);
        box.exec();
        if (box.clickedButton() != removeButton) {
            return;
        }
    }
    QString error;
    if (!removeSourcesFromBin(ids, true, &error)) {
        statusBar()->showMessage(QStringLiteral("Remove failed: %1").arg(error), 6000);
        if (!m_smokeMode) {
            QMessageBox::warning(this, QStringLiteral("Remove from Bin"),
                                 QStringLiteral("The items were not removed: %1").arg(error));
        }
        return;
    }
    statusBar()->showMessage(usedClips > 0
                                 ? QStringLiteral("Removed %1 item(s) and %2 timeline clip(s); media kept on disk")
                                       .arg(ids.size())
                                       .arg(usedClips)
                                 : QStringLiteral("Removed %1 item(s) from the Library; media kept on disk")
                                       .arg(ids.size()),
                             5000);
}

bool MainWindow::placeSourceAt(const QString &sourceId, const QString &trackId, int frame,
                               QString *error) {
    if (sourceId.isEmpty() || sourceById(sourceId).isEmpty()) {
        if (error) {
            *error = QStringLiteral("no such source");
        }
        return false;
    }
    if (trackId.isEmpty()) {
        if (error) {
            *error = QStringLiteral("no track under the drop point");
        }
        return false;
    }
    const int length = sourceLength(sourceId);
    int sourceIn = 0;
    int duration = 25;
    clipRangeForSource(sourceId, length, &sourceIn, &duration);
    const int start = qMax(0, frame);
    const QString clipId = uniqueClipId(QStringLiteral("%1-on-%2").arg(sourceId, trackId));
    const QJsonObject clip{
        {QStringLiteral("id"), clipId},
        {QStringLiteral("source_id"), sourceId},
        {QStringLiteral("resource"), QJsonValue::Null},
        {QStringLiteral("start"), start},
        {QStringLiteral("duration"), duration},
        {QStringLiteral("source_in"), sourceIn},
        {QStringLiteral("speed"), 1.0},
        {QStringLiteral("effects"), QJsonArray()},
        {QStringLiteral("label"), QJsonValue::Null},
        {QStringLiteral("color"), QJsonValue::Null},
    };
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("overwrite_clip")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip"), clip},
    }};
    if (!commitOperations(
            QStringLiteral("drop %1 on %2 @%3").arg(sourceId, trackId).arg(start), operations, error)) {
        return false;
    }
    applySelectionState({qMakePair(trackId, clipId)}, trackId, clipId);
    return true;
}

void MainWindow::onTimelineFilesDropped(const QStringList &paths, int frame, const QString &trackId) {
    if (m_readOnly || m_session.sessionDir().isEmpty() || paths.isEmpty()) {
        return;
    }
    if (isPlaying()) {
        stopPlayback();
    }
    QString dropTrack = trackId;
    if (dropTrack.isEmpty()) {
        dropTrack = m_timeline->activeTrack();
    }
    int placed = 0;
    int nextFrame = qMax(0, frame);
    QStringList failures;
    for (const QString &path : paths) {
        const QFileInfo info(path);
        if (!info.exists() || !info.isFile()) {
            failures << info.fileName();
            continue;
        }
        QString sourceId;
        // Already in the library: reuse the source instead of importing a copy.
        for (const QJsonValue &value : m_status.value(QStringLiteral("sources")).toArray()) {
            const QJsonObject source = value.toObject();
            const QString resource = source.value(QStringLiteral("resource")).toString();
            if (!resource.isEmpty()
                && QFileInfo(resource).absoluteFilePath().compare(info.absoluteFilePath(),
                                                                  Qt::CaseInsensitive) == 0) {
                sourceId = source.value(QStringLiteral("id")).toString();
                break;
            }
        }
        if (sourceId.isEmpty()) {
            sourceId = importMediaFile(path);
        }
        if (sourceId.isEmpty()) {
            failures << info.fileName();
            continue;
        }
        QString error;
        if (!placeSourceAt(sourceId, dropTrack, nextFrame, &error)) {
            failures << QStringLiteral("%1 (%2)").arg(info.fileName(), error);
            continue;
        }
        ++placed;
        nextFrame = qBound(0, nextFrame + 1, qMax(0, m_status.value(QStringLiteral("duration_frames")).toInt()));
    }
    if (!failures.isEmpty()) {
        const QString message =
            QStringLiteral("Drop failed for %1").arg(failures.join(QStringLiteral(", ")));
        statusBar()->showMessage(message, 7000);
        announce(message);
    } else if (placed > 0) {
        const QString message =
            QStringLiteral("Placed %1 file(s) on %2 at frame %3").arg(placed).arg(dropTrack).arg(frame);
        statusBar()->showMessage(message, 5000);
        announce(message);
    }
}

QJsonObject MainWindow::findClip(const QString &trackId, const QString &clipId) const {
    return findClipObject(m_status, trackId, clipId);
}

QString MainWindow::uniqueClipId(const QString &base) const {
    const QJsonArray tracks = m_status.value(QStringLiteral("tracks")).toArray();
    auto taken = [&](const QString &candidate) {
        for (const QJsonValue &trackValue : tracks) {
            const QJsonArray clips = trackValue.toObject().value(QStringLiteral("clips")).toArray();
            for (const QJsonValue &clipValue : clips) {
                if (clipValue.toObject().value(QStringLiteral("id")).toString() == candidate) {
                    return true;
                }
            }
        }
        return false;
    };
    if (!taken(base)) {
        return base;
    }
    for (int n = 2; n < 10000; ++n) {
        const QString candidate = QStringLiteral("%1-%2").arg(base).arg(n);
        if (!taken(candidate)) {
            return candidate;
        }
    }
    return base + QStringLiteral("-copy");
}

void MainWindow::refreshEffects() {
    const QString keepEffectId = m_effectsList->currentItem()
        ? m_effectsList->currentItem()->data(kRoleEffectId).toString()
        : QString();
    const QSignalBlocker blocker(m_effectsList);
    m_effectsList->clear();
    int keepRow = -1;
    auto addEffects = [&](const QString &trackId, const QString &clipId, const QJsonObject &owner,
                          const QString &scope) {
        const QJsonArray effects = owner.value(QStringLiteral("effects")).toArray();
        for (int i = 0; i < effects.size(); ++i) {
            const QJsonObject effect = effects.at(i).toObject();
            const QString id = effect.value(QStringLiteral("id")).toString();
            const QString service = effect.value(QStringLiteral("service")).toString();
            QString line = QStringLiteral("%1 · %2  %3").arg(scope, trackId, service);
            const QJsonObject params = effect.value(QStringLiteral("params")).toObject();
            if (!params.isEmpty()) {
                line += QStringLiteral(" [%1]").arg(formatEffectParams(params));
            }
            const int keyframes = effect.value(QStringLiteral("keyframes")).toArray().size();
            if (keyframes > 0) {
                line += QStringLiteral("  %1 keyframes (%2)")
                            .arg(keyframes)
                            .arg(effect.value(QStringLiteral("keyframe_param")).toString());
            }
            if (effect.value(QStringLiteral("disabled")).toBool()) {
                line += QStringLiteral("  (disabled)");
            }
            auto *item = new QListWidgetItem(line, m_effectsList);
            item->setData(kRoleTrack, trackId);
            item->setData(kRoleClip, clipId);
            item->setData(kRoleIndex, i);
            item->setData(kRoleEffectId, id);
            if (id == keepEffectId) {
                keepRow = m_effectsList->count() - 1;
            }
        }
    };
    const QString ownerTrack = m_selectedClip.isEmpty() ? m_timeline->activeTrack() : m_selectedTrack;
    const QJsonObject track = findTrackObject(m_status, ownerTrack);
    if (!track.isEmpty()) {
        if (!m_selectedClip.isEmpty()) {
            const QJsonObject clip = findClip(m_selectedTrack, m_selectedClip);
            if (!clip.isEmpty()) {
                addEffects(m_selectedTrack, m_selectedClip, clip,
                           QStringLiteral("clip %1").arg(m_selectedClip));
            }
        }
        addEffects(ownerTrack, QString(), track, QStringLiteral("track %1").arg(ownerTrack));
    }
    if (keepRow >= 0) {
        m_effectsList->setCurrentRow(keepRow);
    }
    if (m_effectsEmpty) {
        m_effectsEmpty->setVisible(m_effectsList->count() == 0);
    }
}

QJsonObject MainWindow::selectedEffect(QString *trackId, QString *clipId, int *index) const {
    const QListWidgetItem *item = m_effectsList->currentItem();
    if (!item) {
        return QJsonObject();
    }
    const QString track = item->data(kRoleTrack).toString();
    const QString clip = item->data(kRoleClip).toString();
    const int effectIndex = item->data(kRoleIndex).toInt();
    const QJsonObject trackObj = findTrackObject(m_status, track);
    if (trackObj.isEmpty() || effectIndex < 0) {
        return QJsonObject();
    }
    const QJsonObject owner = clip.isEmpty() ? trackObj : findClipObject(m_status, track, clip);
    const QJsonArray effects = owner.value(QStringLiteral("effects")).toArray();
    if (effectIndex >= effects.size()) {
        return QJsonObject();
    }
    if (trackId) {
        *trackId = track;
    }
    if (clipId) {
        *clipId = clip;
    }
    if (index) {
        *index = effectIndex;
    }
    return effects.at(effectIndex).toObject();
}

void MainWindow::refreshHistory() {
    const QSignalBlocker blocker(m_historyList);
    m_historyList->clear();
    const RpcReply reply = m_session.rpc().call(QStringLiteral("history.list"));
    if (!reply.ok || !reply.result.isArray()) {
        return;
    }
    const QJsonArray entries = reply.result.toArray();
    for (const QJsonValue &value : entries) {
        const QJsonObject entry = value.toObject();
        QString line = QStringLiteral("#%1 %2  %3  [%4]")
                           .arg(entry.value(QStringLiteral("seq")).toInt())
                           .arg(entry.value(QStringLiteral("kind")).toString(),
                                entry.value(QStringLiteral("label")).toString(),
                                entry.value(QStringLiteral("origin")).toString());
        line += QStringLiteral("  by %1").arg(entry.value(QStringLiteral("actor")).toString());
        const QString approvalId = entry.value(QStringLiteral("approval_id")).toString();
        if (!approvalId.isEmpty()) {
            line += QStringLiteral("  approval %1").arg(approvalId);
        }
        auto *item = new QListWidgetItem(line, m_historyList);
        item->setToolTip(QStringLiteral("rev %1 → %2   transaction %3")
                             .arg(entry.value(QStringLiteral("base_revision")).toInt())
                             .arg(entry.value(QStringLiteral("applied_revision")).toInt())
                             .arg(entry.value(QStringLiteral("transaction_id")).toString()));
    }
    if (m_historyList->count() > 0) {
        m_historyList->scrollToBottom();
    }
}

void MainWindow::refreshApprovals() {
    const QSignalBlocker blocker(m_approvalsList);
    m_approvalsList->clear();
    m_pendingApprovals = QJsonArray();
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("approval.list"), QJsonObject{{QStringLiteral("status"), QStringLiteral("pending")}});
    if (!reply.ok) {
        onApprovalSelectionChanged();
        return;
    }
    m_pendingApprovals = reply.result.toObject().value(QStringLiteral("approvals")).toArray();
    for (const QJsonValue &value : m_pendingApprovals) {
        const QJsonObject approval = value.toObject();
        const QJsonObject action = approval.value(QStringLiteral("action")).toObject();
        const QString kind = action.value(QStringLiteral("kind")).toString();
        QString detail;
        if (kind == QStringLiteral("transaction")) {
            const QJsonObject tx = action.value(QStringLiteral("transaction")).toObject();
            detail = tx.value(QStringLiteral("label")).toString();
        } else {
            detail = QStringLiteral("%1 %2").arg(action.value(QStringLiteral("method")).toString(),
                                               action.value(QStringLiteral("params")).toObject()
                                                   .value(QStringLiteral("out")).toString());
        }
        auto *item = new QListWidgetItem(
            QStringLiteral("%1  %2  [%3]  %4")
                .arg(approval.value(QStringLiteral("id")).toString(),
                     approval.value(QStringLiteral("requested_by")).toString(), kind, detail),
            m_approvalsList);
        item->setData(Qt::UserRole, approval.value(QStringLiteral("id")).toString());
        item->setToolTip(approval.value(QStringLiteral("reason")).toString());
    }
    if (m_approvalsList->count() > 0) {
        m_approvalsList->setCurrentRow(0);
    }
    onApprovalSelectionChanged();
}

void MainWindow::onApprovalSelectionChanged() {
    if (m_approvalsList && m_timeline) {
        const QListWidgetItem *item = m_approvalsList->currentItem();
        const QString id = item ? item->data(Qt::UserRole).toString() : QString();
        QJsonObject selected;
        if (!id.isEmpty()) {
            for (const QJsonValue &value : m_pendingApprovals) {
                const QJsonObject approval = value.toObject();
                if (approval.value(QStringLiteral("id")).toString() == id) {
                    selected = approval;
                    break;
                }
            }
        }
        const QJsonObject action = selected.value(QStringLiteral("action")).toObject();
        const QJsonObject transaction = action.value(QStringLiteral("transaction")).toObject();
        const QJsonArray operations =
            action.value(QStringLiteral("kind")).toString() == QStringLiteral("transaction")
                ? transaction.value(QStringLiteral("operations")).toArray()
                : QJsonArray();
        if (operations.isEmpty()) {
            m_timeline->clearApprovalHighlight();
            m_approvalPreviewId.clear();
        } else {
            QStringList tracks;
            QVector<TimelineWidget::ClipRef> allClips;
            QVector<TimelineWidget::ClipRef> clips;
            int firstFrame = -1;
            auto addTrack = [&tracks](const QString &trackId) {
                if (!trackId.isEmpty() && !tracks.contains(trackId)) {
                    tracks << trackId;
                }
            };
            auto addClip = [&addTrack, &allClips](const QString &trackId, const QString &clipId) {
                if (trackId.isEmpty() || clipId.isEmpty()) {
                    return;
                }
                addTrack(trackId);
                const TimelineWidget::ClipRef ref = qMakePair(trackId, clipId);
                if (!allClips.contains(ref)) {
                    allClips << ref;
                }
            };
            auto addFrame = [&firstFrame](const QJsonValue &value) {
                if (!value.isDouble()) {
                    return;
                }
                const int frame = value.toInt();
                if (frame >= 0 && (firstFrame < 0 || frame < firstFrame)) {
                    firstFrame = frame;
                }
            };
            for (const QJsonValue &opValue : operations) {
                const QJsonObject op = opValue.toObject();
                const QString type = op.value(QStringLiteral("op")).toString();
                const QString trackId = op.value(QStringLiteral("track_id")).toString();
                addTrack(trackId);
                addClip(trackId, op.value(QStringLiteral("clip_id")).toString());
                addClip(trackId, op.value(QStringLiteral("outgoing_clip_id")).toString());
                addClip(trackId, op.value(QStringLiteral("incoming_clip_id")).toString());
                if (type == QLatin1String("move_clip")) {
                    const QString clipId = op.value(QStringLiteral("clip_id")).toString();
                    addClip(op.value(QStringLiteral("from_track")).toString(), clipId);
                    addClip(op.value(QStringLiteral("to_track")).toString(), clipId);
                } else if (type == QLatin1String("move_clips")) {
                    for (const QJsonValue &moveValue : op.value(QStringLiteral("moves")).toArray()) {
                        const QJsonObject move = moveValue.toObject();
                        const QString clipId = move.value(QStringLiteral("clip_id")).toString();
                        addClip(move.value(QStringLiteral("from_track")).toString(), clipId);
                        addClip(move.value(QStringLiteral("to_track")).toString(), clipId);
                        addFrame(move.value(QStringLiteral("start")));
                    }
                } else if (type == QLatin1String("add_clip")
                           || type == QLatin1String("insert_clip")
                           || type == QLatin1String("overwrite_clip")
                           || type == QLatin1String("replace_clip")) {
                    const QJsonObject clip = op.value(QStringLiteral("clip")).toObject();
                    addClip(trackId, clip.value(QStringLiteral("id")).toString());
                    addFrame(clip.value(QStringLiteral("start")));
                } else if (type == QLatin1String("split_clip")) {
                    addClip(trackId, op.value(QStringLiteral("new_clip_id")).toString());
                } else if (type == QLatin1String("duplicate_clip")) {
                    addClip(op.value(QStringLiteral("to_track")).toString(),
                            op.value(QStringLiteral("new_clip_id")).toString());
                } else if (type == QLatin1String("add_transition")
                           || type == QLatin1String("update_transition")
                           || type == QLatin1String("restore_transition")) {
                    const QJsonObject transition = op.value(QStringLiteral("transition")).toObject();
                    addTrack(transition.value(QStringLiteral("from_track")).toString());
                    addTrack(transition.value(QStringLiteral("to_track")).toString());
                } else if (type == QLatin1String("add_track")
                           || type == QLatin1String("restore_track")) {
                    addTrack(op.value(QStringLiteral("track")).toObject()
                                 .value(QStringLiteral("id")).toString());
                }
                addFrame(op.value(QStringLiteral("start")));
                addFrame(op.value(QStringLiteral("at")));
                addFrame(op.value(QStringLiteral("frame")));
                const QJsonObject marker = op.value(QStringLiteral("marker")).toObject();
                addFrame(marker.value(QStringLiteral("frame")));
                const QJsonValue zone = op.value(QStringLiteral("zone"));
                if (zone.isObject()) {
                    addFrame(zone.toObject().value(QStringLiteral("start")));
                }
            }
            for (const TimelineWidget::ClipRef &ref : allClips) {
                if (!findClipObject(m_status, ref.first, ref.second).isEmpty()) {
                    clips << ref;
                }
            }
            if (firstFrame < 0) {
                for (const TimelineWidget::ClipRef &ref : clips) {
                    const int start = findClipObject(m_status, ref.first, ref.second)
                                          .value(QStringLiteral("start")).toInt(-1);
                    if (start >= 0 && (firstFrame < 0 || start < firstFrame)) {
                        firstFrame = start;
                    }
                }
            }
            m_timeline->setApprovalHighlight(clips, tracks, firstFrame);
            if (id != m_approvalPreviewId && firstFrame >= 0) {
                const int duration = qMax(0, m_status.value(QStringLiteral("duration_frames")).toInt());
                const int target = qBound(0, firstFrame, duration);
                m_timeline->setPlayhead(target);
                onPlayheadChanged(target);
            }
            m_approvalPreviewId = id;
        }
    }
    updateActions();
}

void MainWindow::stopPlayback() {
    const bool wasReal = m_realPlaying;
    if (m_sourcePlaying) {
        stopSourcePlayback();
    }
    if (m_playTimer.isActive()) {
        m_playTimer.stop();
    }
    if (m_playbackTimer.isActive()) {
        m_playbackTimer.stop();
    }
    // Invalidate any in-flight async chunk; its callback checks the generation.
    ++m_playGeneration;
    m_chunkActive = false;
    m_waitingForChunk = false;
    m_waitingChunkStart = -1;
    m_chunkInFlight = false;
    m_chunkInFlightStart = -1;
    m_readyChunkValid = false;
    m_readyChunk = PlayChunk();
    if (m_realPlaying) {
        m_realPlaying = false;
        m_player.stop();
    }
    clearMeter();
    if (m_preview) {
        m_preview->setBuffering(false);
    }
    updatePlaybackControls();
    if (wasReal) {
        // Show a fresh still at the frame where playback stopped.
        m_previewTimer.start();
    }
}

void MainWindow::invalidatePreviewCache() {
    m_stillCache.clear();
    m_stillCacheOrder.clear();
    ++m_previewGeneration;
}

void MainWindow::storeStillInCache(int frame, const QImage &image) {
    m_stillCache.insert(frame, image);
    m_stillCacheOrder.removeAll(frame);
    m_stillCacheOrder.append(frame);
    // Keep memory bounded: 8 frames at viewer resolution (~2 MB each at
    // 960x540 RGBA) is ~16 MB, fine on the 4 GB target machine.
    while (m_stillCacheOrder.size() > 8) {
        m_stillCache.remove(m_stillCacheOrder.takeFirst());
    }
}

void MainWindow::loadPreview(int frame) {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    if (m_realPlaying) {
        // The playing clip already fills the viewer; don't re-render stills.
        return;
    }
    int clipTotal = 0;
    for (const QJsonValue &trackValue : m_status.value(QStringLiteral("tracks")).toArray()) {
        clipTotal += trackValue.toObject().value(QStringLiteral("clips")).toArray().size();
    }
    if (clipTotal == 0) {
        m_stillWanted = false;
        m_preview->setEmptyAction(QStringLiteral("Import Media"));
        m_preview->showMessage(QStringLiteral("Timeline is empty. Import media to start editing."));
        return;
    }
    m_preview->setEmptyAction(QString());
    const int revision = m_status.value(QStringLiteral("revision")).toInt(-1);
    if (revision != m_previewCacheRevision) {
        invalidatePreviewCache();
        m_previewCacheRevision = revision;
    }
    m_stillWanted = true;
    m_stillWantedFrame = frame;
    // Instant hit: a frame rendered at the current revision is reused as-is.
    if (m_stillCache.contains(frame)) {
        m_preview->showStill(m_stillCache.value(frame), frame);
        m_stillWanted = false;
        return;
    }
    if (m_smokeMode) {
        // The headless smoke test and screenshots expect the still to be on
        // screen as soon as loadPreview() returns.
        fetchPreviewStillSync(frame);
        return;
    }
    // Non-blocking path: show the previous frame (or a hint) immediately and
    // render the new still on a worker thread. The UI thread never waits for
    // melt here.
    m_preview->setPendingMessage(QStringLiteral("Rendering preview (frame %1)...").arg(frame));
    if (m_stillRequestToken == 0) {
        startPreviewStillRequest();
    }
}

void MainWindow::fetchPreviewStillSync(int frame) {
    // Ask for a still sized to the viewer (bounded 320..960 px wide; the host
    // derives the height from the project aspect). Rendering the full 4K
    // profile for a small monitor widget made previews needlessly slow.
    int previewWidth = m_preview ? m_preview->width() : 0;
    if (previewWidth < 320) {
        previewWidth = 960;
    }
    const QJsonObject params{
        {QStringLiteral("frame"), frame},
        {QStringLiteral("out"), QStringLiteral("preview/current.png")},
        {QStringLiteral("width"), qBound(320, previewWidth, 960)},
    };
    const RpcReply reply = m_session.rpc().call(QStringLiteral("preview.frame"), params);
    if (!reply.ok) {
        m_preview->showMessage(QStringLiteral("Preview unavailable: %1").arg(reply.error));
        m_stillWanted = false;
        return;
    }
    const QString output = reply.result.toObject().value(QStringLiteral("output")).toString();
    const QImage image(output);
    if (image.isNull()) {
        m_preview->showMessage(QStringLiteral("Preview still could not be loaded: %1").arg(output));
        m_stillWanted = false;
        return;
    }
    storeStillInCache(frame, image);
    m_preview->showStill(image, frame);
    if (m_stillWantedFrame == frame) {
        m_stillWanted = false;
    }
}

void MainWindow::startPreviewStillRequest() {
    if (m_stillRequestToken != 0 || !m_stillWanted || m_realPlaying
        || m_session.sessionDir().isEmpty()) {
        return;
    }
    const int frame = m_stillWantedFrame;
    int previewWidth = m_preview ? m_preview->width() : 0;
    if (previewWidth < 320) {
        previewWidth = 960;
    }
    const QJsonObject params{
        {QStringLiteral("frame"), frame},
        {QStringLiteral("out"), QStringLiteral("preview/current.png")},
        {QStringLiteral("width"), qBound(320, previewWidth, 960)},
    };
    const int token = ++m_stillRequestToken;
    const int generation = m_previewGeneration;
    m_stillClock.restart();
    AsyncRpc::call(m_session.sessionDir(), QStringLiteral("preview.frame"), params, this,
                   [this, token, generation, frame](const RpcReply &reply) {
                       if (token != m_stillRequestToken) {
                           return; // superseded by a newer session/generation
                       }
                       onPreviewStillReady(generation, frame, reply);
                   });
}

void MainWindow::onPreviewStillReady(int generation, int frame, const RpcReply &reply) {
    // The request that produced this reply is no longer the active one.
    m_stillRequestToken = 0;
    const qint64 elapsedMs = m_stillClock.elapsed();
    if (generation != m_previewGeneration) {
        // The project changed while this still was rendering; drop it and
        // render whatever frame is wanted now, if any.
        if (m_stillWanted && !m_realPlaying) {
            m_preview->setPendingMessage(
                QStringLiteral("Rendering preview (frame %1)...").arg(m_stillWantedFrame));
            startPreviewStillRequest();
        }
        return;
    }
    if (!reply.ok) {
        if (m_stillWanted && m_stillWantedFrame == frame) {
            m_preview->showMessage(QStringLiteral("Preview unavailable: %1").arg(reply.error));
            m_stillWanted = false;
        }
        if (m_stillWanted && !m_realPlaying) {
            startPreviewStillRequest();
        }
        return;
    }
    const QString output = reply.result.toObject().value(QStringLiteral("output")).toString();
    const QImage image(output);
    if (image.isNull()) {
        if (m_stillWanted && m_stillWantedFrame == frame) {
            m_preview->showMessage(QStringLiteral("Preview still could not be loaded: %1").arg(output));
            m_stillWanted = false;
        }
    } else {
        storeStillInCache(frame, image);
        if (!m_realPlaying) {
            m_preview->showStill(image, frame);
            if (m_stillWanted && m_stillWantedFrame == frame) {
                m_stillWanted = false;
                if (elapsedMs > 500) {
                    statusBar()->showMessage(
                        QStringLiteral("Preview frame %1 rendered in %2 s")
                            .arg(frame)
                            .arg(QString::number(elapsedMs / 1000.0, 'f', 1)),
                        3000);
                }
            } else if (m_stillWanted) {
                // The wanted frame moved on while this one was rendering: show
                // what just arrived, then render the latest wanted frame.
                m_preview->setPendingMessage(
                    QStringLiteral("Rendering preview (frame %1)...").arg(m_stillWantedFrame));
            }
        }
    }
    if (m_stillWanted && !m_realPlaying) {
        if (m_stillCache.contains(m_stillWantedFrame)) {
            m_preview->showStill(m_stillCache.value(m_stillWantedFrame), m_stillWantedFrame);
            m_stillWanted = false;
        } else {
            startPreviewStillRequest();
        }
    }
}

bool MainWindow::commitOperations(const QString &label, const QJsonArray &operations, QString *error) {
    if (m_session.sessionDir().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no session");
        }
        return false;
    }
    if (m_readOnly) {
        if (error) {
            *error = QStringLiteral("session is open read-only");
        }
        return false;
    }
    const QJsonObject transaction{
        {QStringLiteral("label"), label},
        {QStringLiteral("actor"), QStringLiteral("shell")},
        {QStringLiteral("base_revision"), m_status.value(QStringLiteral("revision")).toInt()},
        {QStringLiteral("operations"), operations},
    };
    const QJsonObject params{{QStringLiteral("transaction"), transaction}};
    const RpcReply reply = m_session.rpc().call(QStringLiteral("edit.apply"), params);
    if (!reply.ok) {
        if (error) {
            *error = reply.error;
        }
        refreshAll(false);
        return false;
    }
    const QJsonObject outcome = reply.result.toObject();
    refreshAll(false);
    if (outcome.value(QStringLiteral("status")).toString() == QStringLiteral("pending_approval")) {
        const QString approvalId = outcome.value(QStringLiteral("approval")).toObject()
                                       .value(QStringLiteral("id")).toString();
        statusBar()->showMessage(QStringLiteral("Queued for approval %1: %2").arg(approvalId, label), 6000);
    }
    return true;
}

QVector<QPair<QString, QString>> MainWindow::selectedClipsForAction() const {
    QVector<QPair<QString, QString>> selected;
    for (const QPair<QString, QString> &ref : m_selectedClips) {
        if (!findClip(ref.first, ref.second).isEmpty()) {
            selected.append(ref);
        }
    }
    if (selected.isEmpty() && !m_selectedClip.isEmpty()
        && !findClip(m_selectedTrack, m_selectedClip).isEmpty()) {
        selected.append(qMakePair(m_selectedTrack, m_selectedClip));
    }
    return selected;
}

void MainWindow::selectSingleClip(const QString &trackId, const QString &clipId) {
    m_selectedTrack = trackId;
    m_selectedClip = clipId;
    m_selectedClips.clear();
    if (!trackId.isEmpty() && !clipId.isEmpty()) {
        m_selectedClips.append(qMakePair(trackId, clipId));
    }
    m_timeline->setSelection(m_selectedClips, m_selectedTrack, m_selectedClip, false);
}

void MainWindow::applySelectionState(const QVector<QPair<QString, QString>> &clips,
                                     const QString &primaryTrack, const QString &primaryClip) {
    QVector<QPair<QString, QString>> valid;
    for (const QPair<QString, QString> &ref : clips) {
        if (!findClip(ref.first, ref.second).isEmpty() && !valid.contains(ref)) {
            valid.append(ref);
        }
    }
    m_selectedClips = valid;
    m_selectedTrack = primaryTrack;
    m_selectedClip = primaryClip;
    if (!valid.contains(qMakePair(primaryTrack, primaryClip))) {
        if (valid.isEmpty()) {
            m_selectedTrack.clear();
            m_selectedClip.clear();
        } else {
            m_selectedTrack = valid.first().first;
            m_selectedClip = valid.first().second;
        }
    }
    m_timeline->setSelection(m_selectedClips, m_selectedTrack, m_selectedClip, false);
    refreshEffects();
    refreshClipSpeed();
    refreshColorGrade();
    refreshMotion();
    refreshKeyframeEditor();
    updateActions();
    updateStatusBar();
}

void MainWindow::selectClipAt(int frame) {
    const QJsonArray tracks = m_status.value(QStringLiteral("tracks")).toArray();
    // Prefer video tracks so split smoke tests exercise the picture track.
    for (int pass = 0; pass < 2; ++pass) {
        for (const QJsonValue &trackValue : tracks) {
            const QJsonObject track = trackValue.toObject();
            const bool audio = track.value(QStringLiteral("kind")).toString() == QStringLiteral("audio");
            if ((pass == 0) == audio) {
                continue;
            }
            const QJsonArray clips = track.value(QStringLiteral("clips")).toArray();
            for (const QJsonValue &clipValue : clips) {
                const QJsonObject clip = clipValue.toObject();
                const int start = clip.value(QStringLiteral("start")).toInt();
                const int duration = clip.value(QStringLiteral("duration")).toInt();
                if (frame >= start && frame < start + duration) {
                    selectSingleClip(track.value(QStringLiteral("id")).toString(),
                                     clip.value(QStringLiteral("id")).toString());
                    refreshEffects();
                    updateActions();
                    updateStatusBar();
                    return;
                }
            }
        }
    }
}

void MainWindow::onPlayheadChanged(int frame) {
    m_playhead = frame;
    if (!m_realPlaying && !m_previewTimer.isActive()) {
        // Leading-edge throttle: refresh on the first scrub move, then at
        // most once per timer interval, instead of restarting on every move.
        m_previewTimer.start();
    }
    updateStatusBar();
}

void MainWindow::onClipSelected(const QString &trackId, const QString &clipId) {
    // Direct entry point (smoke/inspector flows): a single selected clip.
    m_selectedTrack = trackId;
    m_selectedClip = clipId;
    m_selectedClips.clear();
    if (!trackId.isEmpty() && !clipId.isEmpty() && !findClip(trackId, clipId).isEmpty()) {
        m_selectedClips.append(qMakePair(trackId, clipId));
    }
    m_timeline->setSelection(m_selectedClips, m_selectedTrack, m_selectedClip, false);
    refreshEffects();
    refreshClipSpeed();
    refreshColorGrade();
    refreshMotion();
    refreshKeyframeEditor();
    updateActions();
    updateStatusBar();
}

void MainWindow::onSelectionChanged() {
    m_selectedClips = m_timeline->selectedClips();
    m_selectedTrack = m_timeline->selectedTrack();
    m_selectedClip = m_timeline->selectedClip();
    refreshEffects();
    refreshClipSpeed();
    refreshColorGrade();
    refreshMotion();
    refreshKeyframeEditor();
    updateActions();
    updateStatusBar();
}

void MainWindow::onActiveTrackChanged(const QString &trackId) {
    refreshEffects();
    refreshClipSpeed();
    refreshColorGrade();
    refreshMotion();
    refreshKeyframeEditor();
    updateActions();
    updateStatusBar();
    statusBar()->showMessage(QStringLiteral("Active track: %1").arg(trackId), 2500);
}

void MainWindow::onTrackStateToggleRequested(const QString &trackId, const QString &flag) {
    const QJsonObject track = findTrackObject(m_status, trackId);
    if (track.isEmpty()) {
        return;
    }
    const bool next = !track.value(flag).toBool();
    QJsonObject operation{
        {QStringLiteral("op"), QStringLiteral("set_track_state")},
        {QStringLiteral("track_id"), trackId},
    };
    operation.insert(flag, next);
    const QString verb = flag == QStringLiteral("muted") ? QStringLiteral("mute")
        : flag == QStringLiteral("hidden")                ? QStringLiteral("hide")
                                                          : QStringLiteral("lock");
    QString error;
    if (!commitOperations(QStringLiteral("%1 track %2").arg(verb, trackId), QJsonArray{operation}, &error)) {
        statusBar()->showMessage(QStringLiteral("Track change rejected: %1").arg(error), 8000);
        return;
    }
    statusBar()->showMessage(QStringLiteral("Track %1 %2: %3")
                                 .arg(trackId, flag, next ? QStringLiteral("on") : QStringLiteral("off")),
                             4000);
    m_previewTimer.start();
}

void MainWindow::onTrackReorderRequested(const QString &trackId, int targetDisplayRow) {
    if (m_session.sessionDir().isEmpty() || trackId.isEmpty()) {
        return;
    }
    const QJsonArray trackArray = m_status.value(QStringLiteral("tracks")).toArray();
    QStringList modelOrder;
    QHash<QString, bool> isAudio;
    for (const QJsonValue &value : trackArray) {
        const QJsonObject track = value.toObject();
        const QString id = track.value(QStringLiteral("id")).toString();
        modelOrder.append(id);
        isAudio.insert(id, track.value(QStringLiteral("kind")).toString() == QStringLiteral("audio"));
    }
    const QStringList displayOrder = m_timeline->rowTrackIds();
    const int fromRow = displayOrder.indexOf(trackId);
    if (fromRow < 0 || targetDisplayRow < 0 || targetDisplayRow >= displayOrder.size()
        || targetDisplayRow == fromRow) {
        return;
    }
    if (!modelOrder.contains(trackId)) {
        return;
    }
    const bool audio = isAudio.value(trackId, false);
    // Only same-kind moves are allowed (video among video, audio among audio).
    if (isAudio.value(displayOrder.at(targetDisplayRow), false) != audio) {
        return;
    }
    QStringList newDisplay = displayOrder;
    newDisplay.move(fromRow, targetDisplayRow);
    // The widget renders each kind in reverse model order: video tracks on top
    // (highest first), audio tracks below (highest first). Map the new display
    // order back onto the same-kind slots of the model track list.
    QVector<int> modelSlots;
    for (int i = 0; i < modelOrder.size(); ++i) {
        if (isAudio.value(modelOrder.at(i), false) == audio) {
            modelSlots.append(i);
        }
    }
    QStringList kindDisplay;
    for (const QString &id : newDisplay) {
        if (isAudio.value(id, false) == audio) {
            kindDisplay.append(id);
        }
    }
    if (modelSlots.size() != kindDisplay.size()) {
        return;
    }
    QStringList newModelOrder = modelOrder;
    for (int i = 0; i < modelSlots.size(); ++i) {
        newModelOrder[modelSlots.at(i)] = kindDisplay.at(kindDisplay.size() - 1 - i);
    }
    const int toIndex = newModelOrder.indexOf(trackId);
    if (toIndex < 0 || toIndex == modelOrder.indexOf(trackId)) {
        return;
    }
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("reorder_track")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("to_index"), toIndex},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("reorder track %1").arg(trackId), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Track reorder rejected: %1").arg(error), 8000);
        return;
    }
    m_timeline->setActiveTrack(trackId);
    statusBar()->showMessage(QStringLiteral("Track %1 moved to position %2").arg(trackId).arg(toIndex), 4000);
    m_previewTimer.start();
}

void MainWindow::nudgeSelection(int deltaFrames, int deltaRows) {
    if (!m_timeline) {
        return;
    }
    QString reason;
    if (!m_timeline->nudgeSelectedClips(deltaFrames, deltaRows, &reason) && !reason.isEmpty()) {
        statusBar()->showMessage(reason, 4000);
    }
}

void MainWindow::onClipMoveRequested(const QString &fromTrack, const QString &clipId,
                                     const QString &toTrack, int start) {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("move_clip")},
        {QStringLiteral("from_track"), fromTrack},
        {QStringLiteral("clip_id"), clipId},
        {QStringLiteral("to_track"), toTrack},
        {QStringLiteral("start"), start},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("move %1 to %2@%3").arg(clipId, toTrack).arg(start),
                          operations, &error)) {
        // Snap back to the committed timeline and explain why.
        statusBar()->showMessage(QStringLiteral("Move rejected: %1").arg(error), 8000);
        return;
    }
    selectSingleClip(toTrack, clipId);
    refreshEffects();
    updateActions();
    updateStatusBar();
    statusBar()->showMessage(
        QStringLiteral("Moved %1 from %2 to %3 @%4").arg(clipId, fromTrack, toTrack).arg(start), 4000);
    m_previewTimer.start();
}

void MainWindow::onClipsMoveRequested(const QJsonArray &moves) {
    if (m_session.sessionDir().isEmpty() || moves.isEmpty()) {
        return;
    }
    // Remember the primary clip before the commit prunes stale selection.
    const QString beforePrimaryTrack = m_selectedTrack;
    const QString beforePrimaryClip = m_selectedClip;
    const QJsonObject operation{
        {QStringLiteral("op"), QStringLiteral("move_clips")},
        {QStringLiteral("moves"), moves},
    };
    QString label;
    if (moves.size() == 1) {
        const QJsonObject mv = moves.first().toObject();
        label = QStringLiteral("move %1 to %2@%3")
                    .arg(mv.value(QStringLiteral("clip_id")).toString(),
                         mv.value(QStringLiteral("to_track")).toString())
                    .arg(mv.value(QStringLiteral("start")).toInt());
    } else {
        label = QStringLiteral("move %1 clips").arg(moves.size());
    }
    QString error;
    if (!commitOperations(label, QJsonArray{operation}, &error)) {
        // Snap back to the committed timeline and explain why.
        statusBar()->showMessage(QStringLiteral("Move rejected: %1").arg(error), 8000);
        return;
    }
    QVector<QPair<QString, QString>> moved;
    QString primaryTrack;
    QString primaryClip;
    for (const QJsonValue &value : moves) {
        const QJsonObject mv = value.toObject();
        const QString id = mv.value(QStringLiteral("clip_id")).toString();
        const QString to = mv.value(QStringLiteral("to_track")).toString();
        moved.append(qMakePair(to, id));
        if (id == beforePrimaryClip
            && mv.value(QStringLiteral("from_track")).toString() == beforePrimaryTrack) {
            primaryTrack = to;
            primaryClip = id;
        }
    }
    if (primaryClip.isEmpty() && !moved.isEmpty()) {
        primaryTrack = moved.first().first;
        primaryClip = moved.first().second;
    }
    applySelectionState(moved, primaryTrack, primaryClip);
    if (moved.size() == 1) {
        const QJsonObject mv = moves.first().toObject();
        statusBar()->showMessage(
            QStringLiteral("Moved %1 from %2 to %3 @%4")
                .arg(primaryClip, mv.value(QStringLiteral("from_track")).toString(),
                     mv.value(QStringLiteral("to_track")).toString())
                .arg(mv.value(QStringLiteral("start")).toInt()),
            4000);
    } else {
        statusBar()->showMessage(QStringLiteral("Moved %1 clips together").arg(moved.size()), 4000);
    }
    m_previewTimer.start();
}

void MainWindow::onClipTrimRequested(const QString &trackId, const QString &clipId,
                                     int start, int duration, int sourceIn) {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("trim_clip")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId},
        {QStringLiteral("start"), start},
        {QStringLiteral("duration"), duration},
        {QStringLiteral("source_in"), sourceIn},
    }};
    QString error;
    if (!commitOperations(
            QStringLiteral("trim %1 to %2+%3 @%4").arg(clipId).arg(start).arg(duration).arg(sourceIn),
            operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Trim rejected: %1").arg(error), 8000);
        return;
    }
    selectSingleClip(trackId, clipId);
    refreshEffects();
    updateActions();
    updateStatusBar();
    statusBar()->showMessage(
        QStringLiteral("Trimmed %1 to [%2, %3) from source %4")
            .arg(clipId).arg(start).arg(start + duration).arg(sourceIn),
        4000);
    m_previewTimer.start();
}

void MainWindow::onClipRippleTrimRequested(const QString &trackId, const QString &clipId,
                                           int start, int duration, int sourceIn) {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("ripple_trim_clip")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId},
        {QStringLiteral("start"), start},
        {QStringLiteral("duration"), duration},
        {QStringLiteral("source_in"), sourceIn},
    }};
    QString error;
    if (!commitOperations(
            QStringLiteral("ripple trim %1 to %2+%3 @%4")
                .arg(clipId).arg(start).arg(duration).arg(sourceIn),
            operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Ripple trim rejected: %1").arg(error), 8000);
        return;
    }
    selectSingleClip(trackId, clipId);
    refreshEffects();
    updateActions();
    updateStatusBar();
    statusBar()->showMessage(
        QStringLiteral("Ripple trimmed %1 to [%2, %3); later clips shifted")
            .arg(clipId).arg(start).arg(start + duration),
        4000);
    m_previewTimer.start();
}

// ---------------------------------------------------------------------------
// Edit operations

void MainWindow::undo() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    stopPlayback();
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("edit.undo"), QJsonObject{{QStringLiteral("actor"), QStringLiteral("shell")}});
    if (!reply.ok) {
        statusBar()->showMessage(reply.error, 5000);
        return;
    }
    refreshAll(false);
    m_previewTimer.start();
}

void MainWindow::redo() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    stopPlayback();
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("edit.redo"), QJsonObject{{QStringLiteral("actor"), QStringLiteral("shell")}});
    if (!reply.ok) {
        statusBar()->showMessage(reply.error, 5000);
        return;
    }
    refreshAll(false);
    m_previewTimer.start();
}

void MainWindow::splitAtPlayhead() {
    const QJsonObject clip = m_timeline->selectedClipObject();
    if (clip.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a clip first"), 4000);
        return;
    }
    const int start = clip.value(QStringLiteral("start")).toInt();
    const int duration = clip.value(QStringLiteral("duration")).toInt();
    const int at = m_timeline->playhead();
    if (at <= start || at >= start + duration) {
        statusBar()->showMessage(
            QStringLiteral("Move the playhead inside the selected clip [%1, %2)").arg(start).arg(start + duration),
            5000);
        return;
    }
    const QString clipId = m_timeline->selectedClip();
    const QString trackId = m_timeline->selectedTrack();
    const QString newId = uniqueClipId(QStringLiteral("%1-split-%2").arg(clipId).arg(at));
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("split_clip")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId},
        {QStringLiteral("at"), at},
        {QStringLiteral("new_clip_id"), newId},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("split %1 at %2").arg(clipId).arg(at), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Split failed: %1").arg(error), 8000);
        return;
    }
    selectSingleClip(trackId, newId);
    refreshEffects();
    updateActions();
    updateStatusBar();
    statusBar()->showMessage(QStringLiteral("Split %1 at frame %2 → %3").arg(clipId).arg(at).arg(newId), 4000);
    m_previewTimer.start();
}

void MainWindow::liftSelection() {
    const QVector<QPair<QString, QString>> selected = selectedClipsForAction();
    if (selected.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a clip first"), 4000);
        return;
    }
    QJsonArray operations;
    for (const QPair<QString, QString> &ref : selected) {
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("lift_clip")},
            {QStringLiteral("track_id"), ref.first},
            {QStringLiteral("clip_id"), ref.second},
        });
    }
    const QString label = selected.size() == 1
        ? QStringLiteral("lift %1").arg(selected.first().second)
        : QStringLiteral("lift %1 clips").arg(selected.size());
    QString error;
    if (!commitOperations(label, operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Lift failed: %1").arg(error), 8000);
        return;
    }
    if (selected.size() == 1) {
        statusBar()->showMessage(QStringLiteral("Lifted %1 from %2 (gap left)")
                                     .arg(selected.first().second, selected.first().first),
                                 4000);
    } else {
        statusBar()->showMessage(QStringLiteral("Lifted %1 clips (gaps left)").arg(selected.size()), 4000);
    }
    m_previewTimer.start();
}

void MainWindow::extractSelection() {
    const QVector<QPair<QString, QString>> selected = selectedClipsForAction();
    if (selected.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a clip first"), 4000);
        return;
    }
    QJsonArray operations;
    for (const QPair<QString, QString> &ref : selected) {
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("extract_clip")},
            {QStringLiteral("track_id"), ref.first},
            {QStringLiteral("clip_id"), ref.second},
        });
    }
    const QString label = selected.size() == 1
        ? QStringLiteral("extract %1").arg(selected.first().second)
        : QStringLiteral("extract %1 clips").arg(selected.size());
    QString error;
    if (!commitOperations(label, operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Extract failed: %1").arg(error), 8000);
        return;
    }
    if (selected.size() == 1) {
        statusBar()->showMessage(QStringLiteral("Extracted %1 from %2 (gap closed)")
                                     .arg(selected.first().second, selected.first().first),
                                 4000);
    } else {
        statusBar()->showMessage(QStringLiteral("Extracted %1 clips (gaps closed)").arg(selected.size()), 4000);
    }
    m_previewTimer.start();
}

void MainWindow::duplicateSelection() {
    const QVector<QPair<QString, QString>> selected = selectedClipsForAction();
    if (selected.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a clip first"), 4000);
        return;
    }
    // Copies on the same track keep the selection's relative layout and land
    // right after the selected range on that track, so they never overlap the
    // originals. (An unselected clip in the way makes the host reject the
    // whole batch, which is reported and changes nothing.)
    QHash<QString, int> minStartByTrack;
    QHash<QString, int> maxEndByTrack;
    for (const QPair<QString, QString> &ref : selected) {
        const QJsonObject clip = findClip(ref.first, ref.second);
        const int start = clip.value(QStringLiteral("start")).toInt();
        const int end = start + clip.value(QStringLiteral("duration")).toInt();
        if (!minStartByTrack.contains(ref.first) || start < minStartByTrack.value(ref.first)) {
            minStartByTrack.insert(ref.first, start);
        }
        if (!maxEndByTrack.contains(ref.first) || end > maxEndByTrack.value(ref.first)) {
            maxEndByTrack.insert(ref.first, end);
        }
    }
    QJsonArray operations;
    QVector<QPair<QString, QString>> copies;
    QSet<QString> plannedIds;
    auto makeUniqueId = [&](const QString &base) {
        QString candidate = uniqueClipId(base);
        int n = 2;
        while (plannedIds.contains(candidate)) {
            candidate = uniqueClipId(QStringLiteral("%1-%2").arg(base).arg(n++));
        }
        plannedIds.insert(candidate);
        return candidate;
    };
    for (const QPair<QString, QString> &ref : selected) {
        const QJsonObject clip = findClip(ref.first, ref.second);
        const int start = clip.value(QStringLiteral("start")).toInt();
        const int span = maxEndByTrack.value(ref.first) - minStartByTrack.value(ref.first);
        const int copyStart = start + span;
        const QString newId = makeUniqueId(QStringLiteral("%1-copy").arg(ref.second));
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("duplicate_clip")},
            {QStringLiteral("track_id"), ref.first},
            {QStringLiteral("clip_id"), ref.second},
            {QStringLiteral("new_clip_id"), newId},
            {QStringLiteral("start"), copyStart},
        });
        copies.append(qMakePair(ref.first, newId));
    }
    const QString label = selected.size() == 1
        ? QStringLiteral("duplicate %1 as %2").arg(selected.first().second, copies.first().second)
        : QStringLiteral("duplicate %1 clips").arg(selected.size());
    QString error;
    if (!commitOperations(label, operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Duplicate failed: %1").arg(error), 8000);
        return;
    }
    // Select the copies so the next gesture works on the duplicated set.
    applySelectionState(copies, copies.first().first, copies.first().second);
    if (copies.size() == 1) {
        statusBar()->showMessage(
            QStringLiteral("Duplicated %1 → %2").arg(selected.first().second, copies.first().second), 4000);
    } else {
        statusBar()->showMessage(QStringLiteral("Duplicated %1 clips").arg(copies.size()), 4000);
    }
    m_previewTimer.start();
}

void MainWindow::insertFromBin() {
    const QString sourceId = selectedSourceId();
    if (sourceId.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a bin source first"), 4000);
        return;
    }
    const QString trackId = m_timeline->activeTrack();
    if (trackId.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("No active track"), 4000);
        return;
    }
    const int length = sourceLength(sourceId);
    int sourceIn = 0;
    int duration = 25;
    clipRangeForSource(sourceId, length, &sourceIn, &duration);
    const int start = m_playhead;
    const QString clipId = uniqueClipId(QStringLiteral("%1-on-%2").arg(sourceId, trackId));
    const QJsonObject clip{
        {QStringLiteral("id"), clipId},
        {QStringLiteral("source_id"), sourceId},
        {QStringLiteral("resource"), QJsonValue::Null},
        {QStringLiteral("start"), start},
        {QStringLiteral("duration"), duration},
        {QStringLiteral("source_in"), sourceIn},
        {QStringLiteral("speed"), 1.0},
        {QStringLiteral("effects"), QJsonArray()},
        {QStringLiteral("label"), QJsonValue::Null},
        {QStringLiteral("color"), QJsonValue::Null},
    };
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("insert_clip")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip"), clip},
    }};
    QString error;
    if (!commitOperations(
            QStringLiteral("insert %1 on %2 @%3").arg(sourceId, trackId).arg(start), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Insert rejected: %1").arg(error), 8000);
        return;
    }
    selectSingleClip(trackId, clipId);
    refreshEffects();
    updateActions();
    updateStatusBar();
    statusBar()->showMessage(
        QStringLiteral("Inserted %1 on %2 at %3 (%4 frames)").arg(sourceId, trackId).arg(start).arg(duration), 4000);
    m_previewTimer.start();
}

void MainWindow::overwriteFromBin() {
    const QString sourceId = selectedSourceId();
    if (sourceId.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a bin source first"), 4000);
        return;
    }
    const QString trackId = m_timeline->activeTrack();
    if (trackId.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("No active track"), 4000);
        return;
    }
    const int length = sourceLength(sourceId);
    int sourceIn = 0;
    int duration = 25;
    clipRangeForSource(sourceId, length, &sourceIn, &duration);
    const int start = m_playhead;
    const QString clipId = uniqueClipId(QStringLiteral("%1-on-%2").arg(sourceId, trackId));
    const QJsonObject clip{
        {QStringLiteral("id"), clipId},
        {QStringLiteral("source_id"), sourceId},
        {QStringLiteral("resource"), QJsonValue::Null},
        {QStringLiteral("start"), start},
        {QStringLiteral("duration"), duration},
        {QStringLiteral("source_in"), sourceIn},
        {QStringLiteral("speed"), 1.0},
        {QStringLiteral("effects"), QJsonArray()},
        {QStringLiteral("label"), QJsonValue::Null},
        {QStringLiteral("color"), QJsonValue::Null},
    };
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("overwrite_clip")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip"), clip},
    }};
    QString error;
    if (!commitOperations(
            QStringLiteral("overwrite %1 on %2 @%3").arg(sourceId, trackId).arg(start), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Overwrite rejected: %1").arg(error), 8000);
        return;
    }
    selectSingleClip(trackId, clipId);
    refreshEffects();
    updateActions();
    updateStatusBar();
    statusBar()->showMessage(
        QStringLiteral("Overwrote %1 at %2 with %3 (%4 frames)").arg(trackId).arg(start).arg(sourceId).arg(duration),
        4000);
    m_previewTimer.start();
}

void MainWindow::addTrack() {
    int n = 1;
    QString id;
    do {
        id = QStringLiteral("v%1").arg(n++);
    } while (!findTrackObject(m_status, id).isEmpty());
    const QJsonObject track{
        {QStringLiteral("id"), id},
        {QStringLiteral("kind"), QStringLiteral("video")},
        {QStringLiteral("name"), QStringLiteral("Video %1").arg(id.mid(1))},
        {QStringLiteral("muted"), false},
        {QStringLiteral("hidden"), false},
        {QStringLiteral("locked"), false},
        {QStringLiteral("height"), 52},
        {QStringLiteral("clips"), QJsonArray()},
        {QStringLiteral("effects"), QJsonArray()},
    };
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("add_track")},
        {QStringLiteral("track"), track},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("add video track %1").arg(id), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Add track rejected: %1").arg(error), 8000);
        return;
    }
    m_timeline->setActiveTrack(id);
    refreshEffects();
    statusBar()->showMessage(QStringLiteral("Added video track %1").arg(id), 4000);
}

void MainWindow::addAudioTrack() {
    int n = 1;
    QString id;
    do {
        id = QStringLiteral("a%1").arg(n++);
    } while (!findTrackObject(m_status, id).isEmpty());
    const QJsonObject track{
        {QStringLiteral("id"), id},
        {QStringLiteral("kind"), QStringLiteral("audio")},
        {QStringLiteral("name"), QStringLiteral("Audio %1").arg(id.mid(1))},
        {QStringLiteral("muted"), false},
        {QStringLiteral("hidden"), false},
        {QStringLiteral("locked"), false},
        {QStringLiteral("height"), 52},
        {QStringLiteral("clips"), QJsonArray()},
        {QStringLiteral("effects"), QJsonArray()},
    };
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("add_track")},
        {QStringLiteral("track"), track},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("add audio track %1").arg(id), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Add track rejected: %1").arg(error), 8000);
        return;
    }
    m_timeline->setActiveTrack(id);
    refreshEffects();
    statusBar()->showMessage(QStringLiteral("Added audio track %1").arg(id), 4000);
}

void MainWindow::removeTrack() {
    const QString trackId = m_timeline->activeTrack();
    if (trackId.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("No active track to remove"), 4000);
        return;
    }
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("remove_track")},
        {QStringLiteral("track_id"), trackId},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("remove track %1").arg(trackId), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Remove track rejected: %1").arg(error), 8000);
        return;
    }
    statusBar()->showMessage(QStringLiteral("Removed track %1").arg(trackId), 4000);
}

void MainWindow::setZoneAtPlayhead() {
    const int duration = m_status.value(QStringLiteral("duration_frames")).toInt();
    const int start = m_playhead;
    if (start >= duration) {
        statusBar()->showMessage(QStringLiteral("Move the playhead before the end of the project"), 4000);
        return;
    }
    const int frames = qMin(25, duration - start);
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_zone")},
        {QStringLiteral("zone"), QJsonObject{{QStringLiteral("start"), start}, {QStringLiteral("duration"), frames}}},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("set zone %1+%2").arg(start).arg(frames), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Zone rejected: %1").arg(error), 8000);
        return;
    }
    statusBar()->showMessage(QStringLiteral("Zone set: %1 + %2 frames").arg(start).arg(frames), 4000);
}

void MainWindow::clearZone() {
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_zone")},
        {QStringLiteral("zone"), QJsonValue::Null},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("clear zone"), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Clear zone rejected: %1").arg(error), 8000);
        return;
    }
    statusBar()->showMessage(QStringLiteral("Zone cleared"), 3000);
}

void MainWindow::addMarkerAtPlayhead() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const int frame = m_timeline->playhead();
    const QJsonArray markers = m_status.value(QStringLiteral("markers")).toArray();
    for (const QJsonValue &value : markers) {
        const QJsonObject existing = value.toObject();
        if (existing.value(QStringLiteral("frame")).toInt() == frame) {
            statusBar()->showMessage(
                QStringLiteral("Marker %1 already exists at frame %2")
                    .arg(existing.value(QStringLiteral("id")).toString()).arg(frame),
                4000);
            return;
        }
    }
    const QString id = QStringLiteral("marker-%1").arg(frame);
    QJsonObject marker;
    marker.insert(QStringLiteral("id"), id);
    marker.insert(QStringLiteral("frame"), frame);
    marker.insert(QStringLiteral("text"), QStringLiteral("Marker"));
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("add_marker")},
        {QStringLiteral("marker"), marker},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("add marker at %1").arg(frame), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Marker not added: %1").arg(error), 6000);
        return;
    }
    statusBar()->showMessage(QStringLiteral("Added marker %1 at frame %2").arg(id).arg(frame), 4000);
}

void MainWindow::removeMarkerAtPlayhead() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const int frame = m_timeline->playhead();
    const QJsonArray markers = m_status.value(QStringLiteral("markers")).toArray();
    QString markerId;
    for (const QJsonValue &value : markers) {
        const QJsonObject existing = value.toObject();
        if (existing.value(QStringLiteral("frame")).toInt() == frame) {
            markerId = existing.value(QStringLiteral("id")).toString();
            break;
        }
    }
    if (markerId.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("No marker at frame %1").arg(frame), 4000);
        return;
    }
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("remove_marker")},
        {QStringLiteral("marker_id"), markerId},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("remove marker %1").arg(markerId), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Marker not removed: %1").arg(error), 6000);
        return;
    }
    statusBar()->showMessage(QStringLiteral("Removed marker %1 at frame %2").arg(markerId).arg(frame), 4000);
}

void MainWindow::editMarker(const QString &markerId) {
    QJsonObject marker;
    for (const QJsonValue &value : m_status.value(QStringLiteral("markers")).toArray()) {
        if (value.toObject().value(QStringLiteral("id")).toString() == markerId) {
            marker = value.toObject();
            break;
        }
    }
    if (marker.isEmpty()) {
        return;
    }
    MarkerDialog dialog(marker, m_status.value(QStringLiteral("marker_categories")).toArray(), this);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    applyMarkerEdit(markerId, dialog.text(), dialog.category(), dialog.durationFrames());
}

void MainWindow::applyMarkerEdit(const QString &markerId, const QString &text,
                                 const QString &category, int durationFrames) {
    QJsonObject marker;
    for (const QJsonValue &value : m_status.value(QStringLiteral("markers")).toArray()) {
        if (value.toObject().value(QStringLiteral("id")).toString() == markerId) {
            marker = value.toObject();
            break;
        }
    }
    if (marker.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Unknown marker %1").arg(markerId), 4000);
        return;
    }
    marker.insert(QStringLiteral("text"), text);
    marker.insert(QStringLiteral("category"), category);
    const QJsonArray categories = m_status.value(QStringLiteral("marker_categories")).toArray();
    for (const QJsonValue &value : categories) {
        const QJsonObject entry = value.toObject();
        if (entry.value(QStringLiteral("name")).toString() == category) {
            marker.insert(QStringLiteral("color"), entry.value(QStringLiteral("color")).toString());
            break;
        }
    }
    if (durationFrames > 0) {
        marker.insert(QStringLiteral("duration"), durationFrames);
    } else {
        marker.remove(QStringLiteral("duration"));
    }
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("update_marker")},
        {QStringLiteral("marker"), marker},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("update marker %1").arg(markerId), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Marker not updated: %1").arg(error), 6000);
        return;
    }
    statusBar()->showMessage(QStringLiteral("Updated marker %1").arg(markerId), 4000);
}

// ---------------------------------------------------------------------------
// Native titles (kdenlivetitle with embedded title document)

namespace {

constexpr int kDefaultTitleFrames = 75;
constexpr int kDefaultTitleFontSize = 48;
const char kDefaultTitleColor[] = "#ffffff";

QJsonObject titleFields(const QString &text, int fontSize, const QString &color) {
    return QJsonObject{
        {QStringLiteral("text"), text},
        {QStringLiteral("font_size"), fontSize},
        {QStringLiteral("color"), color.trimmed().toLower()},
    };
}

QString titleCaption(const QString &text) {
    const QString firstLine = text.section(QLatin1Char('\n'), 0, 0).trimmed();
    if (firstLine.isEmpty()) {
        return QStringLiteral("Title");
    }
    return firstLine.left(40);
}

} // namespace

QJsonObject MainWindow::sourceById(const QString &sourceId) const {
    if (sourceId.isEmpty()) {
        return QJsonObject();
    }
    for (const QJsonValue &value : m_status.value(QStringLiteral("sources")).toArray()) {
        const QJsonObject source = value.toObject();
        if (source.value(QStringLiteral("id")).toString() == sourceId) {
            return source;
        }
    }
    return QJsonObject();
}

QJsonObject MainWindow::selectedTitleSource() const {
    const QJsonObject clip = m_timeline->selectedClipObject();
    const QString sourceId = clip.value(QStringLiteral("source_id")).toString();
    if (sourceId.isEmpty()) {
        return QJsonObject();
    }
    const QJsonObject source = sourceById(sourceId);
    if (source.value(QStringLiteral("service")).toString() != QStringLiteral("kdenlivetitle")
        || !source.value(QStringLiteral("title")).isObject()) {
        return QJsonObject();
    }
    return source;
}

bool MainWindow::applyAddTitle(const QString &trackId, const QString &text, int fontSize,
                               const QString &color, QString *error) {
    auto fail = [&](const QString &reason) {
        if (error) {
            *error = reason;
        }
        statusBar()->showMessage(QStringLiteral("Title not added: %1").arg(reason), 6000);
        return false;
    };
    if (m_session.sessionDir().isEmpty()) {
        return fail(QStringLiteral("no session"));
    }
    if (m_readOnly) {
        return fail(QStringLiteral("session is open read-only"));
    }
    if (trackId.isEmpty()) {
        return fail(QStringLiteral("no active video track"));
    }
    const QJsonObject track = findTrackObject(m_status, trackId);
    if (track.isEmpty()) {
        return fail(QStringLiteral("unknown track %1").arg(trackId));
    }
    if (track.value(QStringLiteral("kind")).toString() == QStringLiteral("audio")) {
        return fail(QStringLiteral("track %1 is an audio track").arg(trackId));
    }
    if (text.trimmed().isEmpty()) {
        return fail(QStringLiteral("title text must not be empty"));
    }
    int n = 1;
    while (!sourceById(QStringLiteral("title-%1").arg(n)).isEmpty()) {
        ++n;
    }
    const QString sourceId = QStringLiteral("title-%1").arg(n);
    const QString clipId = uniqueClipId(QStringLiteral("title-clip-%1").arg(n));
    const QJsonObject source{
        {QStringLiteral("id"), sourceId},
        {QStringLiteral("service"), QStringLiteral("kdenlivetitle")},
        {QStringLiteral("resource"), QString()},
        {QStringLiteral("length"), kDefaultTitleFrames},
        {QStringLiteral("caption"), titleCaption(text)},
        {QStringLiteral("hash"), QJsonValue::Null},
        {QStringLiteral("extra"), QJsonObject()},
        {QStringLiteral("title"), titleFields(text, fontSize, color)},
    };
    const QJsonObject clip{
        {QStringLiteral("id"), clipId},
        {QStringLiteral("source_id"), sourceId},
        {QStringLiteral("resource"), QJsonValue::Null},
        {QStringLiteral("start"), qMax(0, m_playhead)},
        {QStringLiteral("duration"), kDefaultTitleFrames},
        {QStringLiteral("source_in"), 0},
        {QStringLiteral("speed"), 1.0},
        {QStringLiteral("effects"), QJsonArray()},
        {QStringLiteral("label"), QJsonValue::Null},
        {QStringLiteral("color"), QJsonValue::Null},
    };
    const QJsonArray operations{
        QJsonObject{{QStringLiteral("op"), QStringLiteral("add_source")},
                    {QStringLiteral("source"), source}},
        QJsonObject{{QStringLiteral("op"), QStringLiteral("add_clip")},
                    {QStringLiteral("track_id"), trackId},
                    {QStringLiteral("clip"), clip}},
    };
    QString reason;
    if (!commitOperations(QStringLiteral("add title %1 at playhead").arg(sourceId), operations,
                          &reason)) {
        return fail(reason);
    }
    statusBar()->showMessage(
        QStringLiteral("Added title %1 on %2 at frame %3").arg(sourceId, trackId).arg(qMax(0, m_playhead)),
        4000);
    return true;
}

bool MainWindow::applyUpdateTitle(const QString &sourceId, const QString &text, int fontSize,
                                  const QString &color, QString *error) {
    auto fail = [&](const QString &reason) {
        if (error) {
            *error = reason;
        }
        statusBar()->showMessage(QStringLiteral("Title not updated: %1").arg(reason), 6000);
        return false;
    };
    if (m_session.sessionDir().isEmpty()) {
        return fail(QStringLiteral("no session"));
    }
    if (m_readOnly) {
        return fail(QStringLiteral("session is open read-only"));
    }
    const QJsonObject source = sourceById(sourceId);
    if (source.isEmpty()) {
        return fail(QStringLiteral("unknown source %1").arg(sourceId));
    }
    if (source.value(QStringLiteral("service")).toString() != QStringLiteral("kdenlivetitle")
        || !source.value(QStringLiteral("title")).isObject()) {
        return fail(QStringLiteral("source %1 is not a title").arg(sourceId));
    }
    if (text.trimmed().isEmpty()) {
        return fail(QStringLiteral("title text must not be empty"));
    }
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("update_title")},
        {QStringLiteral("source_id"), sourceId},
        {QStringLiteral("title"), titleFields(text, fontSize, color)},
    }};
    QString reason;
    if (!commitOperations(QStringLiteral("update title %1").arg(sourceId), operations, &reason)) {
        return fail(reason);
    }
    statusBar()->showMessage(QStringLiteral("Updated title %1").arg(sourceId), 4000);
    return true;
}

void MainWindow::addTitleAtPlayhead() {
    const QString trackId = m_timeline->activeTrack();
    if (trackId.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Activate a video track first"), 4000);
        return;
    }
    if (!m_readOnly
        && findTrackObject(m_status, trackId).value(QStringLiteral("kind")).toString()
            == QStringLiteral("audio")) {
        statusBar()->showMessage(QStringLiteral("Titles need a video track (active track %1 is audio)").arg(trackId), 5000);
        return;
    }
    TitleDialog dialog(QStringLiteral("Title"), kDefaultTitleFontSize,
                       QString::fromLatin1(kDefaultTitleColor), false, this);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    applyAddTitle(trackId, dialog.titleText(), dialog.fontSize(), dialog.color());
}

void MainWindow::editTitle() {
    const QJsonObject source = selectedTitleSource();
    if (source.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a title clip first"), 4000);
        return;
    }
    const QJsonObject title = source.value(QStringLiteral("title")).toObject();
    TitleDialog dialog(title.value(QStringLiteral("text")).toString(),
                       title.value(QStringLiteral("font_size")).toInt(kDefaultTitleFontSize),
                       title.value(QStringLiteral("color")).toString(QString::fromLatin1(kDefaultTitleColor)),
                       true, this);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    applyUpdateTitle(source.value(QStringLiteral("id")).toString(), dialog.titleText(),
                     dialog.fontSize(), dialog.color());
}

// ---------------------------------------------------------------------------
// Effects

void MainWindow::addEffect() {
    QString clipId = m_selectedClip;
    QString trackId = clipId.isEmpty() ? m_timeline->activeTrack() : m_selectedTrack;
    if (trackId.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a clip or activate a track first"), 4000);
        return;
    }
    const QString owner = clipId.isEmpty()
        ? QStringLiteral("track %1").arg(trackId)
        : QStringLiteral("clip %1 on %2").arg(clipId, trackId);
    EffectDialog dialog(owner, QJsonObject(), false, this);
    connect(&dialog, &EffectDialog::presetHovered, this,
            [this](const QString &service, const QJsonObject &params) {
                previewEffectPresetHover(service, params);
            });
    connect(&dialog, &EffectDialog::presetHoverCleared, this, [this] { clearPresetHoverPreview(); });
    if (dialog.exec() != QDialog::Accepted) {
        clearPresetHoverPreview();
        return;
    }
    clearPresetHoverPreview();
    applyAddEffect(trackId, clipId, dialog.service(), dialog.params(), dialog.disabled(),
                   dialog.keyframeParam(), dialog.keyframes());
}

void MainWindow::applyAddEffect(const QString &trackId, const QString &clipId,
                                const QString &service, const QJsonObject &params, bool disabled,
                                const QString &keyframeParam, const QJsonArray &keyframes) {
    if (service.trimmed().isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Effect service must not be empty"), 4000);
        return;
    }
    const QString kfParam = keyframeParam.trimmed();
    if (kfParam.isEmpty() && !keyframes.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Effect keyframes need a keyframe parameter name"), 4000);
        return;
    }
    if (!kfParam.isEmpty() && keyframes.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Effect keyframe parameter needs at least one keyframe"), 4000);
        return;
    }
    if (!kfParam.isEmpty() && params.contains(kfParam)) {
        statusBar()->showMessage(
            QStringLiteral("Parameter '%1' is animated and cannot also be a static parameter").arg(kfParam),
            4000);
        return;
    }
    QString effectId;
    for (int n = m_effectCounter + 1; n < 100000; ++n) {
        effectId = QStringLiteral("fx-%1-%2").arg(service).arg(n);
        if (!effectIdExists(m_status, effectId)) {
            m_effectCounter = n;
            break;
        }
    }
    const QJsonObject effect{
        {QStringLiteral("id"), effectId},
        {QStringLiteral("service"), service},
        {QStringLiteral("params"), params},
        {QStringLiteral("keyframe_param"),
         kfParam.isEmpty() ? QJsonValue(QJsonValue::Null) : QJsonValue(kfParam)},
        {QStringLiteral("keyframes"), keyframes},
        {QStringLiteral("disabled"), disabled},
        {QStringLiteral("in_range"), QJsonValue::Null},
    };
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("add_effect")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId.isEmpty() ? QJsonValue::Null : QJsonValue(clipId)},
        {QStringLiteral("effect"), effect},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("add effect %1 on %2").arg(service, clipId.isEmpty() ? trackId : clipId),
                          operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Effect rejected: %1").arg(error), 8000);
        return;
    }
    for (int row = 0; row < m_effectsList->count(); ++row) {
        if (m_effectsList->item(row)->data(kRoleEffectId).toString() == effectId) {
            m_effectsList->setCurrentRow(row);
            break;
        }
    }
    updateActions();
    statusBar()->showMessage(QStringLiteral("Added effect %1 (%2)").arg(effectId, service), 4000);
    m_previewTimer.start();
}

void MainWindow::editEffect() {
    QString trackId, clipId;
    int index = -1;
    const QJsonObject effect = selectedEffect(&trackId, &clipId, &index);
    if (effect.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select an effect in the effect stack first"), 4000);
        return;
    }
    const QString owner = clipId.isEmpty()
        ? QStringLiteral("track %1").arg(trackId)
        : QStringLiteral("clip %1 on %2").arg(clipId, trackId);
    EffectDialog dialog(owner, effect, true, this);
    connect(&dialog, &EffectDialog::presetHovered, this,
            [this](const QString &service, const QJsonObject &params) {
                previewEffectPresetHover(service, params);
            });
    connect(&dialog, &EffectDialog::presetHoverCleared, this, [this] { clearPresetHoverPreview(); });
    if (dialog.exec() != QDialog::Accepted) {
        clearPresetHoverPreview();
        return;
    }
    clearPresetHoverPreview();
    applyUpdateEffect(trackId, clipId, index, dialog.params(), dialog.disabled(),
                      dialog.keyframeParam(), dialog.keyframes());
}

void MainWindow::applyUpdateEffect(const QString &trackId, const QString &clipId, int effectIndex,
                                   const QJsonObject &params, bool disabled,
                                   const QString &keyframeParam, const QJsonArray &keyframes) {
    const QJsonObject trackObj = findTrackObject(m_status, trackId);
    const QJsonObject owner = clipId.isEmpty() ? trackObj : findClipObject(m_status, trackId, clipId);
    const QJsonArray effects = owner.value(QStringLiteral("effects")).toArray();
    if (effectIndex < 0 || effectIndex >= effects.size()) {
        statusBar()->showMessage(QStringLiteral("That effect no longer exists"), 4000);
        return;
    }
    const QString kfParam = keyframeParam.trimmed();
    if (kfParam.isEmpty() && !keyframes.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Effect keyframes need a keyframe parameter name"), 4000);
        return;
    }
    if (!kfParam.isEmpty() && keyframes.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Effect keyframe parameter needs at least one keyframe"), 4000);
        return;
    }
    if (!kfParam.isEmpty() && params.contains(kfParam)) {
        statusBar()->showMessage(
            QStringLiteral("Parameter '%1' is animated and cannot also be a static parameter").arg(kfParam),
            4000);
        return;
    }
    QJsonObject updated = effects.at(effectIndex).toObject();
    const QString effectId = updated.value(QStringLiteral("id")).toString();
    updated.insert(QStringLiteral("params"), params);
    updated.insert(QStringLiteral("keyframe_param"),
                   kfParam.isEmpty() ? QJsonValue(QJsonValue::Null) : QJsonValue(kfParam));
    updated.insert(QStringLiteral("keyframes"), keyframes);
    updated.insert(QStringLiteral("disabled"), disabled);
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("update_effect")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId.isEmpty() ? QJsonValue::Null : QJsonValue(clipId)},
        {QStringLiteral("effect"), updated},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("update effect %1").arg(effectId), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Effect update rejected: %1").arg(error), 8000);
        return;
    }
    for (int row = 0; row < m_effectsList->count(); ++row) {
        if (m_effectsList->item(row)->data(kRoleEffectId).toString() == effectId) {
            m_effectsList->setCurrentRow(row);
            break;
        }
    }
    updateActions();
    statusBar()->showMessage(QStringLiteral("Updated effect %1").arg(effectId), 4000);
    m_previewTimer.start();
}

void MainWindow::removeEffect() {
    QString trackId, clipId;
    int index = -1;
    const QJsonObject effect = selectedEffect(&trackId, &clipId, &index);
    if (effect.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select an effect in the effect stack first"), 4000);
        return;
    }
    applyRemoveEffect(trackId, clipId, index);
}

void MainWindow::applyRemoveEffect(const QString &trackId, const QString &clipId, int effectIndex) {
    const QJsonObject trackObj = findTrackObject(m_status, trackId);
    const QJsonObject owner = clipId.isEmpty() ? trackObj : findClipObject(m_status, trackId, clipId);
    const QJsonArray effects = owner.value(QStringLiteral("effects")).toArray();
    if (effectIndex < 0 || effectIndex >= effects.size()) {
        return;
    }
    const QString effectId = effects.at(effectIndex).toObject().value(QStringLiteral("id")).toString();
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("remove_effect")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId.isEmpty() ? QJsonValue::Null : QJsonValue(clipId)},
        {QStringLiteral("effect_id"), effectId},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("remove effect %1").arg(effectId), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Effect removal rejected: %1").arg(error), 8000);
        return;
    }
    updateActions();
    statusBar()->showMessage(QStringLiteral("Removed effect %1").arg(effectId), 4000);
    m_previewTimer.start();
}

// ---------------------------------------------------------------------------
// Transitions (user compositions between tracks)

void MainWindow::refreshTransitions() {
    if (!m_transitionsList) {
        return;
    }
    const QString keepId = m_transitionsList->currentItem()
        ? m_transitionsList->currentItem()->data(kRoleTransitionId).toString()
        : QString();
    const QSignalBlocker blocker(m_transitionsList);
    m_transitionsList->clear();
    int keepRow = -1;
    const QJsonArray transitions = m_status.value(QStringLiteral("transitions")).toArray();
    for (const QJsonValue &value : transitions) {
        const QJsonObject transition = value.toObject();
        const QString id = transition.value(QStringLiteral("id")).toString();
        const QString service = transition.value(QStringLiteral("service")).toString();
        const QString from = transition.value(QStringLiteral("from_track")).toString();
        const QString to = transition.value(QStringLiteral("to_track")).toString();
        QString line = QStringLiteral("%1 - %2  %3 -> %4")
                           .arg(id, service,
                                from.isEmpty() ? QStringLiteral("background") : from, to);
        const QJsonObject params = transition.value(QStringLiteral("params")).toObject();
        if (!params.isEmpty()) {
            line += QStringLiteral(" [%1]").arg(formatEffectParams(params));
        }
        if (transition.value(QStringLiteral("disabled")).toBool()) {
            line += QStringLiteral("  (disabled)");
        }
        auto *item = new QListWidgetItem(line, m_transitionsList);
        item->setData(kRoleTransitionId, id);
        if (id == keepId) {
            keepRow = m_transitionsList->count() - 1;
        }
    }
    if (keepRow >= 0) {
        m_transitionsList->setCurrentRow(keepRow);
    }
    if (m_transitionsEmpty) {
        m_transitionsEmpty->setVisible(m_transitionsList->count() == 0);
    }
}

QJsonObject MainWindow::selectedTransition() const {
    const QListWidgetItem *item = m_transitionsList ? m_transitionsList->currentItem() : nullptr;
    if (!item) {
        return QJsonObject();
    }
    const QString id = item->data(kRoleTransitionId).toString();
    for (const QJsonValue &value : m_status.value(QStringLiteral("transitions")).toArray()) {
        const QJsonObject transition = value.toObject();
        if (transition.value(QStringLiteral("id")).toString() == id) {
            return transition;
        }
    }
    return QJsonObject();
}

void MainWindow::jlCutSelected() {
    const QString trackId = m_selectedTrack.isEmpty() ? m_timeline->activeTrack()
                                                      : m_selectedTrack;
    if (trackId.isEmpty() || m_selectedClip.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a clip on an audio track first"), 4000);
        return;
    }
    const QJsonObject track = findTrackObject(m_status, trackId);
    if (track.value(QStringLiteral("kind")).toString() != QStringLiteral("audio")) {
        statusBar()->showMessage(
            QStringLiteral("J/L cuts roll an audio cut point; %1 is not an audio track").arg(trackId),
            5000);
        return;
    }
    const QJsonObject selected = findClip(trackId, m_selectedClip);
    if (selected.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Selected clip %1 is no longer on %2")
                                     .arg(m_selectedClip, trackId), 4000);
        return;
    }
    const int start = selected.value(QStringLiteral("start")).toInt();
    const int end = start + selected.value(QStringLiteral("duration")).toInt();
    QString outgoingId;
    QString incomingId;
    for (const QJsonValue &value : track.value(QStringLiteral("clips")).toArray()) {
        const QJsonObject clip = value.toObject();
        const QString id = clip.value(QStringLiteral("id")).toString();
        if (id.isEmpty() || id == m_selectedClip) {
            continue;
        }
        const int clipStart = clip.value(QStringLiteral("start")).toInt();
        const int clipEnd = clipStart + clip.value(QStringLiteral("duration")).toInt();
        if (clipStart == end) {
            // The selected clip is the outgoing side of this cut.
            outgoingId = m_selectedClip;
            incomingId = id;
            break;
        }
        if (clipEnd == start) {
            // The selected clip is the incoming side of this cut.
            outgoingId = id;
            incomingId = m_selectedClip;
            break;
        }
    }
    if (outgoingId.isEmpty()) {
        statusBar()->showMessage(
            QStringLiteral("Clip %1 on %2 has no adjacent clip to roll a cut against")
                .arg(m_selectedClip, trackId), 5000);
        return;
    }
    JlCutDialog dialog(trackId, outgoingId, incomingId, this);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    if (applyJlCut(trackId, outgoingId, incomingId, dialog.frames())) {
        m_previewTimer.start();
    }
}

bool MainWindow::applyJlCut(const QString &trackId, const QString &outgoingId,
                            const QString &incomingId, int frames) {
    const QString kind = frames > 0 ? QStringLiteral("J-cut") : QStringLiteral("L-cut");
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("jl_cut")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("outgoing_clip_id"), outgoingId},
        {QStringLiteral("incoming_clip_id"), incomingId},
        {QStringLiteral("frames"), frames},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("%1 %2 -> %3 by %4 frames")
                              .arg(kind, outgoingId, incomingId)
                              .arg(qAbs(frames)),
                          operations, &error)) {
        statusBar()->showMessage(QStringLiteral("%1 rejected: %2").arg(kind, error), 8000);
        return false;
    }
    statusBar()->showMessage(QStringLiteral("%1 %2 -> %3 by %4 frames")
                                 .arg(kind, outgoingId, incomingId)
                                 .arg(qAbs(frames)),
                             4000);
    return true;
}

void MainWindow::addTransition() {
    const QString preferred = m_selectedTrack.isEmpty() ? m_timeline->activeTrack()
                                                        : m_selectedTrack;
    TransitionDialog dialog(QJsonObject(), m_status.value(QStringLiteral("tracks")).toArray(),
                            false, preferred, this);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    const bool ok = applyAddTransition(dialog.service(), dialog.fromTrack(), dialog.toTrack(),
                                       dialog.params(), dialog.disabled());
    if (ok) {
        m_previewTimer.start();
    }
}

void MainWindow::editTransition() {
    const QJsonObject transition = selectedTransition();
    if (transition.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a transition first"), 4000);
        return;
    }
    TransitionDialog dialog(transition, m_status.value(QStringLiteral("tracks")).toArray(),
                            true, QString(), this);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    const bool ok = applyUpdateTransition(transition.value(QStringLiteral("id")).toString(),
                                          dialog.service(), dialog.fromTrack(), dialog.toTrack(),
                                          dialog.params(), dialog.disabled());
    if (ok) {
        m_previewTimer.start();
    }
}

void MainWindow::removeTransition() {
    const QJsonObject transition = selectedTransition();
    if (transition.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a transition first"), 4000);
        return;
    }
    if (applyRemoveTransition(transition.value(QStringLiteral("id")).toString())) {
        m_previewTimer.start();
    }
}

bool MainWindow::applyAddTransition(const QString &service, const QString &fromTrack,
                                    const QString &toTrack, const QJsonObject &params,
                                    bool disabled, const QString &id) {
    QString transitionId = id.trimmed();
    if (transitionId.isEmpty()) {
        for (int n = 1; n < 10000; ++n) {
            const QString candidate = QStringLiteral("tr-%1").arg(n);
            bool taken = false;
            for (const QJsonValue &value : m_status.value(QStringLiteral("transitions")).toArray()) {
                if (value.toObject().value(QStringLiteral("id")).toString() == candidate) {
                    taken = true;
                    break;
                }
            }
            if (!taken) {
                transitionId = candidate;
                break;
            }
        }
    }
    if (transitionId.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Transition add rejected: no free transition id"), 6000);
        return false;
    }
    const QJsonObject transition{
        {QStringLiteral("id"), transitionId},
        {QStringLiteral("service"), service},
        {QStringLiteral("from_track"),
         fromTrack.isEmpty() ? QJsonValue(QJsonValue::Null) : QJsonValue(fromTrack)},
        {QStringLiteral("to_track"), toTrack},
        {QStringLiteral("params"), params},
        {QStringLiteral("disabled"), disabled},
    };
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("add_transition")},
        {QStringLiteral("transition"), transition},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("add transition %1").arg(transitionId), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Transition add rejected: %1").arg(error), 8000);
        return false;
    }
    for (int row = 0; row < m_transitionsList->count(); ++row) {
        if (m_transitionsList->item(row)->data(kRoleTransitionId).toString() == transitionId) {
            m_transitionsList->setCurrentRow(row);
            break;
        }
    }
    updateActions();
    statusBar()->showMessage(QStringLiteral("Added transition %1 (%2)").arg(transitionId, service), 4000);
    return true;
}

bool MainWindow::applyUpdateTransition(const QString &id, const QString &service,
                                       const QString &fromTrack, const QString &toTrack,
                                       const QJsonObject &params, bool disabled) {
    QJsonObject transition;
    for (const QJsonValue &value : m_status.value(QStringLiteral("transitions")).toArray()) {
        const QJsonObject candidate = value.toObject();
        if (candidate.value(QStringLiteral("id")).toString() == id) {
            transition = candidate;
            break;
        }
    }
    if (transition.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Transition %1 no longer exists").arg(id), 6000);
        return false;
    }
    transition.insert(QStringLiteral("service"), service);
    transition.insert(QStringLiteral("from_track"),
                      fromTrack.isEmpty() ? QJsonValue(QJsonValue::Null) : QJsonValue(fromTrack));
    transition.insert(QStringLiteral("to_track"), toTrack);
    transition.insert(QStringLiteral("params"), params);
    transition.insert(QStringLiteral("disabled"), disabled);
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("update_transition")},
        {QStringLiteral("transition"), transition},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("update transition %1").arg(id), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Transition update rejected: %1").arg(error), 8000);
        return false;
    }
    for (int row = 0; row < m_transitionsList->count(); ++row) {
        if (m_transitionsList->item(row)->data(kRoleTransitionId).toString() == id) {
            m_transitionsList->setCurrentRow(row);
            break;
        }
    }
    updateActions();
    statusBar()->showMessage(QStringLiteral("Updated transition %1").arg(id), 4000);
    return true;
}

bool MainWindow::applyRemoveTransition(const QString &id) {
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("remove_transition")},
        {QStringLiteral("transition_id"), id},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("remove transition %1").arg(id), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Transition removal rejected: %1").arg(error), 8000);
        return false;
    }
    updateActions();
    statusBar()->showMessage(QStringLiteral("Removed transition %1").arg(id), 4000);
    return true;
}

// ---------------------------------------------------------------------------
// Clip speed (per-clip MLT timewarp producer)

void MainWindow::showInspectorTab(const QString &title) {
    if (!m_inspectorTabs) {
        return;
    }
    for (int i = 0; i < m_inspectorTabs->count(); ++i) {
        if (m_inspectorTabs->tabText(i) == title) {
            m_inspectorTabs->setCurrentIndex(i);
            return;
        }
    }
}

void MainWindow::updateClipSpeedInfo() {
    if (!m_clipSpeedInfo || !m_clipSpeed) {
        return;
    }
    const QJsonObject clip = m_selectedClip.isEmpty()
        ? QJsonObject()
        : findClip(m_selectedTrack, m_selectedClip);
    if (clip.isEmpty()) {
        m_clipSpeedInfo->setText(QStringLiteral("0.5x = slow motion, 1x = normal, 2x = double speed"));
        return;
    }
    if (!clip.value(QStringLiteral("source_id")).isString()) {
        m_clipSpeedInfo->setText(QStringLiteral("This clip is not backed by a media source, so it cannot change speed"));
        return;
    }
    const double current = clip.value(QStringLiteral("speed")).toDouble(1.0);
    const double duration = clip.value(QStringLiteral("duration")).toDouble(1.0);
    const double sourceFrames = duration * current;
    const double speed = m_clipSpeed->value();
    const double timelineFrames = qMax(1.0, double(qRound(sourceFrames / speed)));
    const double sourceIn = clip.value(QStringLiteral("source_in")).toDouble(0.0) * (current / speed);
    m_clipSpeedInfo->setText(
        QStringLiteral("Now %1x over %2 frames (source %3 frames, in %4).\n"
                       "At %5x: %6 frames on the timeline (source in %7).")
            .arg(current, 0, 'f', 2)
            .arg(qRound(duration))
            .arg(qRound(sourceFrames))
            .arg(qRound(clip.value(QStringLiteral("source_in")).toDouble(0.0)))
            .arg(speed, 0, 'f', 2)
            .arg(qRound(timelineFrames))
            .arg(qRound(sourceIn)));
}

void MainWindow::refreshClipSpeed() {
    if (!m_clipSpeed) {
        return;
    }
    const QJsonObject clip = m_selectedClip.isEmpty()
        ? QJsonObject()
        : findClip(m_selectedTrack, m_selectedClip);
    const bool hasClip = !clip.isEmpty();
    const bool sourceBacked = hasClip && clip.value(QStringLiteral("source_id")).isString();
    const bool canEdit = hasClip && sourceBacked && !m_readOnly && !m_session.sessionDir().isEmpty();
    {
        const QSignalBlocker blocker(m_clipSpeed);
        m_clipSpeed->setValue(hasClip ? clip.value(QStringLiteral("speed")).toDouble(1.0) : 1.0);
    }
    if (m_clipSpeedSlider) {
        m_clipSpeedSlider->setDoubleValue(m_clipSpeed->value());
        m_clipSpeedSlider->setEnabled(canEdit);
    }
    m_clipSpeed->setEnabled(canEdit);
    if (m_clipSpeedReset) {
        m_clipSpeedReset->setEnabled(canEdit);
    }
    if (m_clipSpeedApply) {
        m_clipSpeedApply->setEnabled(canEdit);
    }
    if (m_clipRamp) {
        m_clipRamp->setEnabled(canEdit);
    }
    if (m_clipRampApply) {
        m_clipRampApply->setEnabled(canEdit);
    }
    if (m_btnCopyAttributes) {
        m_btnCopyAttributes->setEnabled(hasClip);
    }
    if (m_btnPasteAttributes) {
        m_btnPasteAttributes->setEnabled(canEdit && !m_copiedAttributes.isEmpty());
    }
    applyClipSectionState();
    if (m_clipSpeedTarget) {
        if (!hasClip) {
            m_clipSpeedTarget->setText(QStringLiteral("Select a clip on the timeline"));
        } else {
            const double speed = clip.value(QStringLiteral("speed")).toDouble(1.0);
            const int frames = clip.value(QStringLiteral("duration")).toInt();
            m_clipSpeedTarget->setText(QStringLiteral("%1 on %2  -  %3 frames at %4x")
                                           .arg(m_selectedClip, m_selectedTrack)
                                           .arg(frames)
                                           .arg(speed, 0, 'f', 2));
        }
    }
    updateClipSpeedInfo();
}

bool MainWindow::applySetClipSpeed(const QString &trackId, const QString &clipId, double speed) {
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_clip_speed")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId},
        {QStringLiteral("speed"), speed},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("set speed %1x for %2").arg(speed, 0, 'f', 2).arg(clipId),
                          operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Speed change rejected: %1").arg(error), 8000);
        refreshClipSpeed();
        return false;
    }
    statusBar()->showMessage(QStringLiteral("Clip %1 speed %2x").arg(clipId).arg(speed, 0, 'f', 2), 4000);
    refreshClipSpeed();
    return true;
}

bool MainWindow::applySetClipSpeedRamp(const QString &trackId, const QString &clipId,
                                       const QString &pointsText) {
    const QString trimmed = pointsText.trimmed();
    if (trimmed.isEmpty()) {
        statusBar()->showMessage(
            QStringLiteral("Speed ramp rejected: enter points like 0:0.5, 0.5:2"), 6000);
        return false;
    }
    QJsonArray points;
    const QStringList parts = trimmed.split(QLatin1Char(','), Qt::SkipEmptyParts);
    for (const QString &part : parts) {
        const QString piece = part.trimmed();
        const int colon = piece.indexOf(QLatin1Char(':'));
        bool atOk = false;
        bool speedOk = false;
        const double at = colon > 0 ? piece.left(colon).trimmed().toDouble(&atOk) : 0.0;
        const double speed =
            colon > 0 ? piece.mid(colon + 1).trimmed().toDouble(&speedOk) : 0.0;
        if (!atOk || !speedOk) {
            statusBar()->showMessage(
                QStringLiteral("Speed ramp rejected: invalid point '%1' (expected at:speed)")
                    .arg(piece),
                6000);
            return false;
        }
        points.append(QJsonObject{{QStringLiteral("at"), at},
                                  {QStringLiteral("speed"), speed}});
    }
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_clip_speed_ramp")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId},
        {QStringLiteral("points"), points},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("set speed ramp for %1").arg(clipId), operations,
                          &error)) {
        statusBar()->showMessage(QStringLiteral("Speed ramp rejected: %1").arg(error), 8000);
        refreshClipSpeed();
        return false;
    }
    statusBar()->showMessage(QStringLiteral("Speed ramp applied to %1 (%2 segment(s))")
                                 .arg(clipId)
                                 .arg(points.size()),
                             4000);
    refreshClipSpeed();
    return true;
}

// ---------------------------------------------------------------------------
// Colour grade (lift / gamma / gain on the selected video clip)

// True when `id` is the base effect id (`grade-lgg`, `motion-qtblend`,
// `grade-lut`) or one of its uniquely-suffixed per-clip copies (`grade-lgg-2`):
// the engine gives the base id to the first clip and suffixes later ones.
static bool effectIdMatches(const QString &id, const QString &base)
{
    return id == base || id.startsWith(base + QLatin1Char('-'));
}

QJsonObject MainWindow::colorGradeOfClip(const QJsonObject &clip) const {
    for (const QJsonValue &value : clip.value(QStringLiteral("effects")).toArray()) {
        const QJsonObject fx = value.toObject();
        if (!effectIdMatches(fx.value(QStringLiteral("id")).toString(), QStringLiteral("grade-lgg"))
            || fx.value(QStringLiteral("service")).toString() != QStringLiteral("lift_gamma_gain")) {
            continue;
        }
        const QJsonObject params = fx.value(QStringLiteral("params")).toObject();
        const auto triple = [&](const QString &prefix, double fallback) {
            QJsonArray out;
            for (const char *ch : {"r", "g", "b"}) {
                const QString key = prefix + QLatin1String(ch);
                out.append(params.contains(key) ? params.value(key).toDouble(fallback) : fallback);
            }
            return out;
        };
        return QJsonObject{
            {QStringLiteral("lift"), triple(QStringLiteral("lift_"), 0.0)},
            {QStringLiteral("gamma"), triple(QStringLiteral("gamma_"), 1.0)},
            {QStringLiteral("gain"), triple(QStringLiteral("gain_"), 1.0)},
        };
    }
    return QJsonObject{
        {QStringLiteral("lift"), QJsonArray{0.0, 0.0, 0.0}},
        {QStringLiteral("gamma"), QJsonArray{1.0, 1.0, 1.0}},
        {QStringLiteral("gain"), QJsonArray{1.0, 1.0, 1.0}},
    };
}

void MainWindow::setColorGradeControls(const QJsonObject &grade) {
    QDoubleSpinBox *rows[3][3] = {
        {m_colorLift[0], m_colorLift[1], m_colorLift[2]},
        {m_colorGamma[0], m_colorGamma[1], m_colorGamma[2]},
        {m_colorGain[0], m_colorGain[1], m_colorGain[2]},
    };
    ParamSlider *sliders[3][3] = {
        {m_colorLiftSlider[0], m_colorLiftSlider[1], m_colorLiftSlider[2]},
        {m_colorGammaSlider[0], m_colorGammaSlider[1], m_colorGammaSlider[2]},
        {m_colorGainSlider[0], m_colorGainSlider[1], m_colorGainSlider[2]},
    };
    const char *keys[3] = {"lift", "gamma", "gain"};
    for (int r = 0; r < 3; ++r) {
        const QJsonArray values = grade.value(QLatin1String(keys[r])).toArray();
        for (int c = 0; c < 3; ++c) {
            if (!rows[r][c]) {
                continue;
            }
            const QSignalBlocker blocker(rows[r][c]);
            const double fallback = r == 0 ? 0.0 : 1.0;
            rows[r][c]->setValue(values.at(c).toDouble(fallback));
            if (sliders[r][c]) {
                sliders[r][c]->setDoubleValue(rows[r][c]->value());
            }
        }
    }
    if (m_colorPreset) {
        const QSignalBlocker blocker(m_colorPreset);
        QString match = QStringLiteral("custom");
        for (const ColorPresetDef &preset : kColorPresets) {
            const QJsonArray lift = grade.value(QStringLiteral("lift")).toArray();
            const QJsonArray gamma = grade.value(QStringLiteral("gamma")).toArray();
            const QJsonArray gain = grade.value(QStringLiteral("gain")).toArray();
            bool same = true;
            for (int c = 0; c < 3; ++c) {
                same = same && qAbs(lift.at(c).toDouble() - preset.lift[c]) < 0.005
                    && qAbs(gamma.at(c).toDouble() - preset.gamma[c]) < 0.005
                    && qAbs(gain.at(c).toDouble() - preset.gain[c]) < 0.005;
            }
            if (same) {
                match = QString::fromLatin1(preset.name);
                break;
            }
        }
        const int index = m_colorPreset->findData(match);
        if (index >= 0) {
            m_colorPreset->setCurrentIndex(index);
        }
    }
}

QJsonObject MainWindow::colorGradeFromControls() const {
    auto triple = [](QDoubleSpinBox *const boxes[3]) {
        return QJsonArray{boxes[0] ? boxes[0]->value() : 0.0,
                          boxes[1] ? boxes[1]->value() : 0.0,
                          boxes[2] ? boxes[2]->value() : 0.0};
    };
    return QJsonObject{
        {QStringLiteral("lift"), triple(m_colorLift)},
        {QStringLiteral("gamma"), triple(m_colorGamma)},
        {QStringLiteral("gain"), triple(m_colorGain)},
    };
}

void MainWindow::updateColorGradeInfo() {
    if (!m_colorInfo) {
        return;
    }
    const QJsonObject clip = m_selectedClip.isEmpty()
        ? QJsonObject()
        : findClip(m_selectedTrack, m_selectedClip);
    const QJsonObject track = findTrackObject(m_status, m_selectedTrack);
    const bool isVideo = track.value(QStringLiteral("kind")).toString() == QStringLiteral("video");
    if (clip.isEmpty()) {
        m_colorInfo->setText(QStringLiteral("Select a video clip to grade"));
        return;
    }
    if (!isVideo) {
        m_colorInfo->setText(QStringLiteral("%1 on %2 is not a video clip").arg(m_selectedClip, m_selectedTrack));
        return;
    }
    bool graded = false;
    for (const QJsonValue &value : clip.value(QStringLiteral("effects")).toArray()) {
        const QJsonObject fx = value.toObject();
        if (effectIdMatches(fx.value(QStringLiteral("id")).toString(), QStringLiteral("grade-lgg"))
            && fx.value(QStringLiteral("service")).toString() == QStringLiteral("lift_gamma_gain")) {
            graded = true;
            break;
        }
    }
    m_colorInfo->setText(QStringLiteral("%1 on %2  -  %3")
                             .arg(m_selectedClip, m_selectedTrack,
                                  graded ? QStringLiteral("graded (lift / gamma / gain)")
                                         : QStringLiteral("no grade")));
}

void MainWindow::refreshColorGrade() {
    if (!m_colorHost) {
        return;
    }
    const QJsonObject clip = m_selectedClip.isEmpty()
        ? QJsonObject()
        : findClip(m_selectedTrack, m_selectedClip);
    const QJsonObject track = findTrackObject(m_status, m_selectedTrack);
    const bool isVideo = track.value(QStringLiteral("kind")).toString() == QStringLiteral("video");
    const bool hasSession = !m_session.sessionDir().isEmpty();
    const bool canEdit = !clip.isEmpty() && isVideo && !m_readOnly && hasSession;
    setColorGradeControls(clip.isEmpty() ? QJsonObject() : colorGradeOfClip(clip));
    for (QDoubleSpinBox *box : m_colorLift) {
        if (box) box->setEnabled(canEdit);
    }
    for (QDoubleSpinBox *box : m_colorGamma) {
        if (box) box->setEnabled(canEdit);
    }
    for (QDoubleSpinBox *box : m_colorGain) {
        if (box) box->setEnabled(canEdit);
    }
    for (ParamSlider *slider : m_colorLiftSlider) {
        if (slider) slider->setEnabled(canEdit);
    }
    for (ParamSlider *slider : m_colorGammaSlider) {
        if (slider) slider->setEnabled(canEdit);
    }
    for (ParamSlider *slider : m_colorGainSlider) {
        if (slider) slider->setEnabled(canEdit);
    }
    if (m_colorLiftRowReset) m_colorLiftRowReset->setEnabled(canEdit);
    if (m_colorGammaRowReset) m_colorGammaRowReset->setEnabled(canEdit);
    if (m_colorGainRowReset) m_colorGainRowReset->setEnabled(canEdit);
    if (m_colorPreset) {
        m_colorPreset->setEnabled(canEdit);
    }
    if (m_colorApply) {
        m_colorApply->setEnabled(canEdit);
    }
    if (m_colorReset) {
        m_colorReset->setEnabled(canEdit);
    }
    const QString lut = clip.isEmpty() ? QString() : lutPathOfClip(clip);
    if (m_lutPath) {
        m_lutPath->setText(lut);
        m_lutPath->setEnabled(canEdit);
    }
    if (m_lutBrowse) {
        m_lutBrowse->setEnabled(canEdit);
    }
    if (m_lutApply) {
        m_lutApply->setEnabled(canEdit);
    }
    if (m_lutClear) {
        m_lutClear->setEnabled(canEdit && !lut.isEmpty());
    }
    if (m_lutInfo) {
        m_lutInfo->setText(lut.isEmpty() ? QStringLiteral("No LUT")
                                         : QStringLiteral("LUT: %1").arg(QFileInfo(lut).fileName()));
    }
    updateColorGradeInfo();
}

void MainWindow::applyColorGradePreset(int index) {
    if (!m_colorPreset || index < 0 || !m_colorApply || !m_colorApply->isEnabled()) {
        return;
    }
    const QString name = m_colorPreset->itemData(index).toString();
    for (const ColorPresetDef &preset : kColorPresets) {
        if (name == QLatin1String(preset.name)) {
            const QJsonObject grade{
                {QStringLiteral("lift"), QJsonArray{preset.lift[0], preset.lift[1], preset.lift[2]}},
                {QStringLiteral("gamma"), QJsonArray{preset.gamma[0], preset.gamma[1], preset.gamma[2]}},
                {QStringLiteral("gain"), QJsonArray{preset.gain[0], preset.gain[1], preset.gain[2]}},
            };
            setColorGradeControls(grade);
            applySetClipGrade(m_selectedTrack, m_selectedClip, grade);
            return;
        }
    }
}

bool MainWindow::applySetClipGrade(const QString &trackId, const QString &clipId, const QJsonObject &grade) {
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_clip_grade")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId},
        {QStringLiteral("grade"), grade},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("set colour grade for %1").arg(clipId), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Colour grade rejected: %1").arg(error), 8000);
        refreshColorGrade();
        return false;
    }
    statusBar()->showMessage(QStringLiteral("Colour grade applied to %1").arg(clipId), 4000);
    refreshColorGrade();
    return true;
}

QString MainWindow::lutPathOfClip(const QJsonObject &clip) const {
    for (const QJsonValue &value : clip.value(QStringLiteral("effects")).toArray()) {
        const QJsonObject fx = value.toObject();
        if (effectIdMatches(fx.value(QStringLiteral("id")).toString(), QStringLiteral("grade-lut"))
            && fx.value(QStringLiteral("service")).toString() == QStringLiteral("avfilter.lut3d")) {
            const QString path = fx.value(QStringLiteral("params")).toObject()
                                     .value(QStringLiteral("av.file")).toString().trimmed();
            if (!path.isEmpty()) {
                return path;
            }
        }
    }
    return QString();
}

bool MainWindow::applySetClipLut(const QString &trackId, const QString &clipId, const QString &rawPath) {
    QString path = rawPath.trimmed();
    if (!path.isEmpty()) {
        const QFileInfo info(path);
        const QString suffix = info.suffix().toLower();
        if (!info.isFile()) {
            statusBar()->showMessage(QStringLiteral("LUT rejected: file not found: %1").arg(path), 8000);
            return false;
        }
        if (suffix != QStringLiteral("cube") && suffix != QStringLiteral("3dl")
            && suffix != QStringLiteral("dat") && suffix != QStringLiteral("m3d")) {
            statusBar()->showMessage(
                QStringLiteral("LUT rejected: file must be .cube, .3dl, .dat or .m3d"), 8000);
            return false;
        }
        path = info.absoluteFilePath();
    }
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_clip_lut")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId},
        {QStringLiteral("path"), path},
    }};
    QString error;
    if (!commitOperations(path.isEmpty() ? QStringLiteral("clear LUT on %1").arg(clipId)
                                         : QStringLiteral("set LUT for %1").arg(clipId),
                          operations, &error)) {
        statusBar()->showMessage(QStringLiteral("LUT rejected: %1").arg(error), 8000);
        refreshColorGrade();
        return false;
    }
    statusBar()->showMessage(path.isEmpty() ? QStringLiteral("LUT cleared from %1").arg(clipId)
                                            : QStringLiteral("LUT applied to %1").arg(clipId),
                             4000);
    refreshColorGrade();
    return true;
}

// ---------------------------------------------------------------------------
// Motion (zoom / reposition on the selected video clip)

QJsonObject MainWindow::motionOfClip(const QJsonObject &clip) const {
    for (const QJsonValue &value : clip.value(QStringLiteral("effects")).toArray()) {
        const QJsonObject fx = value.toObject();
        if (!effectIdMatches(fx.value(QStringLiteral("id")).toString(), QStringLiteral("motion-qtblend"))
            || fx.value(QStringLiteral("service")).toString() != QStringLiteral("qtblend")) {
            continue;
        }
        double zoom = 1.0, centerX = 0.5, centerY = 0.5;
        if (parseMotionRect(fx.value(QStringLiteral("params")).toObject()
                                .value(QStringLiteral("rect")).toString(),
                            &zoom, &centerX, &centerY)) {
            return QJsonObject{
                {QStringLiteral("zoom"), zoom},
                {QStringLiteral("center_x"), centerX},
                {QStringLiteral("center_y"), centerY},
            };
        }
    }
    return QJsonObject{
        {QStringLiteral("zoom"), 1.0},
        {QStringLiteral("center_x"), 0.5},
        {QStringLiteral("center_y"), 0.5},
    };
}

void MainWindow::setMotionControls(const QJsonObject &motion) {
    const double zoom = motion.value(QStringLiteral("zoom")).toDouble(1.0);
    const double centerX = motion.value(QStringLiteral("center_x")).toDouble(0.5);
    const double centerY = motion.value(QStringLiteral("center_y")).toDouble(0.5);
    if (m_motionZoom) {
        const QSignalBlocker blocker(m_motionZoom);
        m_motionZoom->setValue(zoom);
    }
    if (m_motionCenterX) {
        const QSignalBlocker blocker(m_motionCenterX);
        m_motionCenterX->setValue(centerX);
    }
    if (m_motionCenterY) {
        const QSignalBlocker blocker(m_motionCenterY);
        m_motionCenterY->setValue(centerY);
    }
    if (m_motionZoomSlider) {
        m_motionZoomSlider->setDoubleValue(m_motionZoom ? m_motionZoom->value() : zoom);
    }
    if (m_motionCenterXSlider) {
        m_motionCenterXSlider->setDoubleValue(m_motionCenterX ? m_motionCenterX->value() : centerX);
    }
    if (m_motionCenterYSlider) {
        m_motionCenterYSlider->setDoubleValue(m_motionCenterY ? m_motionCenterY->value() : centerY);
    }
    if (m_motionPreset) {
        const QSignalBlocker blocker(m_motionPreset);
        QString match = QStringLiteral("custom");
        for (const MotionPresetDef &preset : kMotionPresets) {
            if (qAbs(zoom - preset.zoom) < 0.005 && qAbs(centerX - preset.centerX) < 0.005
                && qAbs(centerY - preset.centerY) < 0.005) {
                match = QString::fromLatin1(preset.name);
                break;
            }
        }
        const int index = m_motionPreset->findData(match);
        if (index >= 0) {
            m_motionPreset->setCurrentIndex(index);
        }
    }
}

QJsonObject MainWindow::motionFromControls() const {
    return QJsonObject{
        {QStringLiteral("zoom"), m_motionZoom ? m_motionZoom->value() : 1.0},
        {QStringLiteral("center_x"), m_motionCenterX ? m_motionCenterX->value() : 0.5},
        {QStringLiteral("center_y"), m_motionCenterY ? m_motionCenterY->value() : 0.5},
    };
}

void MainWindow::updateMotionInfo() {
    if (!m_motionInfo) {
        return;
    }
    const QJsonObject clip = m_selectedClip.isEmpty()
        ? QJsonObject()
        : findClip(m_selectedTrack, m_selectedClip);
    const QJsonObject track = findTrackObject(m_status, m_selectedTrack);
    const bool isVideo = track.value(QStringLiteral("kind")).toString() == QStringLiteral("video");
    if (clip.isEmpty()) {
        m_motionInfo->setText(QStringLiteral("Select a video clip to move"));
        return;
    }
    if (!isVideo) {
        m_motionInfo->setText(QStringLiteral("%1 on %2 is not a video clip").arg(m_selectedClip, m_selectedTrack));
        return;
    }
    bool moved = false;
    for (const QJsonValue &value : clip.value(QStringLiteral("effects")).toArray()) {
        const QJsonObject fx = value.toObject();
        if (effectIdMatches(fx.value(QStringLiteral("id")).toString(), QStringLiteral("motion-qtblend"))
            && fx.value(QStringLiteral("service")).toString() == QStringLiteral("qtblend")) {
            moved = true;
            break;
        }
    }
    m_motionInfo->setText(QStringLiteral("%1 on %2  -  %3")
                             .arg(m_selectedClip, m_selectedTrack,
                                  moved ? QStringLiteral("zoomed / repositioned")
                                        : QStringLiteral("fit to frame")));
}

void MainWindow::refreshMotion() {
    if (!m_motionHost) {
        return;
    }
    const QJsonObject clip = m_selectedClip.isEmpty()
        ? QJsonObject()
        : findClip(m_selectedTrack, m_selectedClip);
    const QJsonObject track = findTrackObject(m_status, m_selectedTrack);
    const bool isVideo = track.value(QStringLiteral("kind")).toString() == QStringLiteral("video");
    const bool hasSession = !m_session.sessionDir().isEmpty();
    const bool canEdit = !clip.isEmpty() && isVideo && !m_readOnly && hasSession;
    setMotionControls(clip.isEmpty() ? QJsonObject() : motionOfClip(clip));
    if (m_motionZoom) m_motionZoom->setEnabled(canEdit);
    if (m_motionCenterX) m_motionCenterX->setEnabled(canEdit);
    if (m_motionCenterY) m_motionCenterY->setEnabled(canEdit);
    if (m_motionZoomSlider) m_motionZoomSlider->setEnabled(canEdit);
    if (m_motionCenterXSlider) m_motionCenterXSlider->setEnabled(canEdit);
    if (m_motionCenterYSlider) m_motionCenterYSlider->setEnabled(canEdit);
    if (m_motionZoomReset) m_motionZoomReset->setEnabled(canEdit);
    if (m_motionCenterXReset) m_motionCenterXReset->setEnabled(canEdit);
    if (m_motionCenterYReset) m_motionCenterYReset->setEnabled(canEdit);
    if (m_motionPreset) m_motionPreset->setEnabled(canEdit);
    if (m_motionApply) m_motionApply->setEnabled(canEdit);
    if (m_motionReset) m_motionReset->setEnabled(canEdit);
    updateMotionInfo();
}

void MainWindow::applyMotionPreset(int index) {
    if (!m_motionPreset || index < 0 || !m_motionApply || !m_motionApply->isEnabled()) {
        return;
    }
    const QString name = m_motionPreset->itemData(index).toString();
    for (const MotionPresetDef &preset : kMotionPresets) {
        if (name == QLatin1String(preset.name)) {
            const QJsonObject motion{
                {QStringLiteral("zoom"), preset.zoom},
                {QStringLiteral("center_x"), preset.centerX},
                {QStringLiteral("center_y"), preset.centerY},
            };
            setMotionControls(motion);
            applySetClipMotion(m_selectedTrack, m_selectedClip, motion);
            return;
        }
    }
}

bool MainWindow::applySetClipMotion(const QString &trackId, const QString &clipId, const QJsonObject &motion) {
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_clip_motion")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId},
        {QStringLiteral("motion"), motion},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("set motion for %1").arg(clipId), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Motion rejected: %1").arg(error), 8000);
        refreshMotion();
        return false;
    }
    statusBar()->showMessage(QStringLiteral("Motion applied to %1").arg(clipId), 4000);
    refreshMotion();
    return true;
}

// ---------------------------------------------------------------------------
// Keyframe graph editor (Inspector Keyframes tab)

void MainWindow::refreshKeyframeEditor() {
    if (!m_kfEffectCombo || !m_kfGraph || !m_kfInfo) {
        return;
    }
    const QJsonObject clip = m_selectedClip.isEmpty()
        ? QJsonObject()
        : findClip(m_selectedTrack, m_selectedClip);
    const QJsonArray effects = clip.value(QStringLiteral("effects")).toArray();
    const QString previousKey = m_kfEffectCombo->currentData().toJsonObject()
                                    .value(QStringLiteral("key")).toString();
    struct Candidate {
        QString key;
        QString label;
        int index;
        QString param;
    };
    QVector<Candidate> candidates;
    for (int i = 0; i < effects.size(); ++i) {
        const QJsonObject effect = effects.at(i).toObject();
        const QString effectId = effect.value(QStringLiteral("id")).toString();
        QString param = effect.value(QStringLiteral("keyframe_param")).toString();
        if (param.isEmpty()) {
            const QJsonObject params = effect.value(QStringLiteral("params")).toObject();
            for (auto it = params.begin(); it != params.end(); ++it) {
                if (it.value().isDouble()) {
                    param = it.key();
                    break;
                }
            }
        }
        if (param.isEmpty()) {
            continue;
        }
        const QString service = effect.value(QStringLiteral("service")).toString();
        Candidate candidate;
        candidate.key = effectId + QLatin1Char('/') + param;
        candidate.label = QStringLiteral("%1 (%2)").arg(service.isEmpty() ? effectId : service, param);
        candidate.index = i;
        candidate.param = param;
        candidates.append(candidate);
    }
    const bool canEdit = !candidates.isEmpty() && !m_readOnly && !m_session.sessionDir().isEmpty();
    int keep = 0;
    {
        const QSignalBlocker blocker(m_kfEffectCombo);
        m_kfEffectCombo->clear();
        for (int i = 0; i < candidates.size(); ++i) {
            const Candidate &candidate = candidates.at(i);
            m_kfEffectCombo->addItem(
                candidate.label,
                QJsonObject{{QStringLiteral("key"), candidate.key},
                            {QStringLiteral("index"), candidate.index},
                            {QStringLiteral("param"), candidate.param}});
            if (candidate.key == previousKey) {
                keep = i;
            }
        }
        if (!candidates.isEmpty()) {
            m_kfEffectCombo->setCurrentIndex(keep);
        }
    }
    m_kfEffectCombo->setEnabled(canEdit);
    m_kfGraph->setEnabled(canEdit);
    if (candidates.isEmpty()) {
        m_kfGraph->setKeyframes(QJsonArray(), 1);
        m_kfInterp->setEnabled(false);
        m_kfRemove->setEnabled(false);
        m_kfApply->setEnabled(false);
        if (m_kfPrev) m_kfPrev->setEnabled(false);
        if (m_kfNext) m_kfNext->setEnabled(false);
        if (m_kfCount) m_kfCount->setText(QStringLiteral("0 keyframes"));
        m_kfInfo->setText(clip.isEmpty()
                              ? QStringLiteral("Select a clip with an effect to animate")
                              : QStringLiteral("No effect with a numeric parameter on this clip"));
        return;
    }
    loadKeyframeEffect();
}

void MainWindow::loadKeyframeEffect() {
    if (!m_kfGraph || !m_kfEffectCombo || !m_kfInfo) {
        return;
    }
    const QJsonObject data = m_kfEffectCombo->currentData().toJsonObject();
    const int index = data.value(QStringLiteral("index")).toInt(-1);
    const QString param = data.value(QStringLiteral("param")).toString();
    const QJsonObject clip = m_selectedClip.isEmpty()
        ? QJsonObject()
        : findClip(m_selectedTrack, m_selectedClip);
    const QJsonArray effects = clip.value(QStringLiteral("effects")).toArray();
    if (index < 0 || index >= effects.size()) {
        m_kfGraph->setKeyframes(QJsonArray(), 1);
        updateKeyframeInfo();
        return;
    }
    const QJsonObject effect = effects.at(index).toObject();
    const int duration = std::max(1, clip.value(QStringLiteral("duration")).toInt());
    QJsonArray keyframes = effect.value(QStringLiteral("keyframes")).toArray();
    const QString animatedParam = effect.value(QStringLiteral("keyframe_param")).toString();
    if (keyframes.isEmpty()) {
        const double value = effect.value(QStringLiteral("params")).toObject()
                                 .value(param).toDouble();
        keyframes.append(QJsonObject{{QStringLiteral("frame"), 0},
                                     {QStringLiteral("value"), value},
                                     {QStringLiteral("interpolation"), QStringLiteral("linear")}});
    }
    Q_UNUSED(animatedParam);
    m_kfGraph->setKeyframes(keyframes, duration);
    updateKeyframeInfo();
}

void MainWindow::updateKeyframeInfo() {
    if (!m_kfGraph || !m_kfInfo) {
        return;
    }
    const bool editable = m_kfEffectCombo && m_kfEffectCombo->isEnabled();
    const bool hasSelection = m_kfGraph->selectedIndex() >= 0;
    if (m_kfInterp) {
        const QSignalBlocker blocker(m_kfInterp);
        const int interpIndex = m_kfInterp->findData(m_kfGraph->selectedInterpolation());
        m_kfInterp->setCurrentIndex(interpIndex < 0 ? 0 : interpIndex);
        m_kfInterp->setEnabled(editable && hasSelection);
    }
    if (m_kfRemove) {
        m_kfRemove->setEnabled(editable && hasSelection && m_kfGraph->pointCount() > 1);
    }
    if (m_kfApply) {
        m_kfApply->setEnabled(editable);
    }
    if (m_kfCount) {
        const int count = m_kfGraph->pointCount();
        if (hasSelection) {
            m_kfCount->setText(QStringLiteral("%1 of %2 selected").arg(m_kfGraph->selectedIndex() + 1).arg(count));
        } else {
            m_kfCount->setText(count == 1 ? QStringLiteral("1 keyframe")
                                          : QStringLiteral("%1 keyframes").arg(count));
        }
    }
    if (m_kfPrev) {
        m_kfPrev->setEnabled(editable && m_kfGraph->pointCount() > 0);
    }
    if (m_kfNext) {
        m_kfNext->setEnabled(editable && m_kfGraph->pointCount() > 0);
    }
    if (!hasSelection) {
        m_kfInfo->setText(QStringLiteral("Click the graph to add a keyframe; drag to move, double-click to remove."));
        return;
    }
    const QJsonObject data = m_kfEffectCombo ? m_kfEffectCombo->currentData().toJsonObject() : QJsonObject();
    m_kfInfo->setText(
        QStringLiteral("%1: %2 keyframe(s) over %3 frames - selected frame %4 = %5 (%6)")
            .arg(data.value(QStringLiteral("param")).toString())
            .arg(m_kfGraph->pointCount())
            .arg(m_kfGraph->durationFrames())
            .arg(m_kfGraph->selectedFrame())
            .arg(QString::number(m_kfGraph->selectedValue(), 'g', 6))
            .arg(m_kfGraph->selectedInterpolation()));
}

bool MainWindow::applyKeyframeEdits() {
    if (!m_kfGraph || !m_kfEffectCombo || !m_kfApply || !m_kfApply->isEnabled()) {
        return false;
    }
    const QJsonObject data = m_kfEffectCombo->currentData().toJsonObject();
    const int index = data.value(QStringLiteral("index")).toInt(-1);
    const QString param = data.value(QStringLiteral("param")).toString();
    const QJsonObject clip = findClip(m_selectedTrack, m_selectedClip);
    const QJsonArray effects = clip.value(QStringLiteral("effects")).toArray();
    if (index < 0 || index >= effects.size() || param.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Keyframes rejected: that effect no longer exists"), 5000);
        refreshKeyframeEditor();
        return false;
    }
    const QJsonArray keyframes = m_kfGraph->keyframes();
    if (keyframes.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Keyframes rejected: add at least one keyframe"), 5000);
        return false;
    }
    QJsonObject updated = effects.at(index).toObject();
    const QString effectId = updated.value(QStringLiteral("id")).toString();
    QJsonObject params = updated.value(QStringLiteral("params")).toObject();
    params.remove(param);
    updated.insert(QStringLiteral("params"), params);
    updated.insert(QStringLiteral("keyframe_param"), param);
    updated.insert(QStringLiteral("keyframes"), keyframes);
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("update_effect")},
        {QStringLiteral("track_id"), m_selectedTrack},
        {QStringLiteral("clip_id"), QJsonValue(m_selectedClip)},
        {QStringLiteral("effect"), updated},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("edit keyframes %1").arg(effectId), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Keyframes rejected: %1").arg(error), 8000);
        refreshKeyframeEditor();
        return false;
    }
    refreshKeyframeEditor();
    statusBar()->showMessage(
        QStringLiteral("Saved %1 keyframe(s) on %2 (%3)").arg(keyframes.size()).arg(effectId, param), 4000);
    return true;
}

// ---------------------------------------------------------------------------
// Inspector QoL: debounced slider commits, live and hover previews, attribute
// copy/paste, parameter resets and Clip tab section state

void MainWindow::scheduleInspectorCommit(const QString &kind) {
    if (m_readOnly || m_session.sessionDir().isEmpty() || m_selectedClip.isEmpty()
        || m_selectedTrack.isEmpty() || findClip(m_selectedTrack, m_selectedClip).isEmpty()) {
        return;
    }
    m_debounceKind = kind;
    if (m_inspectorDebounce) {
        m_inspectorDebounce->start();
    }
    if (m_livePreviewTimer) {
        m_livePreviewTimer->start();
    }
}

bool MainWindow::inspectorDebounceActive() const {
    return (m_inspectorDebounce && m_inspectorDebounce->isActive())
        || (m_livePreviewTimer && m_livePreviewTimer->isActive());
}

bool MainWindow::flushInspectorDebounce() {
    if (m_inspectorDebounce) {
        m_inspectorDebounce->stop();
    }
    if (m_livePreviewTimer) {
        m_livePreviewTimer->stop();
    }
    const QString kind = m_debounceKind;
    m_debounceKind.clear();
    if (kind.isEmpty() || m_selectedClip.isEmpty() || m_selectedTrack.isEmpty() || m_readOnly
        || m_session.sessionDir().isEmpty()) {
        return false;
    }
    const QString trackId = m_selectedTrack;
    const QString clipId = m_selectedClip;
    if (kind == QLatin1String("grade")) {
        return applySetClipGrade(trackId, clipId, colorGradeFromControls());
    }
    if (kind == QLatin1String("motion")) {
        return applySetClipMotion(trackId, clipId, motionFromControls());
    }
    if (kind == QLatin1String("speed")) {
        return applySetClipSpeed(trackId, clipId, m_clipSpeed ? m_clipSpeed->value() : 1.0);
    }
    return false;
}

bool MainWindow::renderProjectPreview(const QJsonArray &operations, const QString &label,
                                      const QString &outName) {
    if (m_session.sessionDir().isEmpty() || operations.isEmpty()) {
        return false;
    }
    const QJsonObject transaction{
        {QStringLiteral("label"), label},
        {QStringLiteral("actor"), QStringLiteral("shell")},
        {QStringLiteral("base_revision"), m_status.value(QStringLiteral("revision")).toInt()},
        {QStringLiteral("operations"), operations},
    };
    int previewWidth = m_preview ? m_preview->width() : 0;
    if (previewWidth < 320) {
        previewWidth = 960;
    }
    const QJsonObject params{
        {QStringLiteral("frame"), m_playhead},
        {QStringLiteral("out"), QStringLiteral("preview/%1").arg(outName)},
        {QStringLiteral("width"), qBound(320, previewWidth, 960)},
        {QStringLiteral("transaction"), transaction},
    };
    const RpcReply reply = m_session.rpc().call(QStringLiteral("preview.frame"), params);
    if (!reply.ok) {
        return false;
    }
    const QString output = reply.result.toObject().value(QStringLiteral("output")).toString();
    if (output.isEmpty()) {
        return false;
    }
    const QImage image(output);
    if (image.isNull()) {
        return false;
    }
    if (m_preview && !m_realPlaying) {
        m_preview->showStill(image, m_playhead);
    }
    return true;
}

bool MainWindow::renderLiveInspectorPreview() {
    const QString kind = m_debounceKind;
    if (kind.isEmpty() || m_selectedClip.isEmpty() || m_selectedTrack.isEmpty() || m_readOnly
        || m_session.sessionDir().isEmpty() || m_realPlaying
        || findClip(m_selectedTrack, m_selectedClip).isEmpty()) {
        return false;
    }
    QJsonArray operations;
    if (kind == QLatin1String("grade")) {
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("set_clip_grade")},
            {QStringLiteral("track_id"), m_selectedTrack},
            {QStringLiteral("clip_id"), m_selectedClip},
            {QStringLiteral("grade"), colorGradeFromControls()},
        });
    } else if (kind == QLatin1String("motion")) {
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("set_clip_motion")},
            {QStringLiteral("track_id"), m_selectedTrack},
            {QStringLiteral("clip_id"), m_selectedClip},
            {QStringLiteral("motion"), motionFromControls()},
        });
    } else if (kind == QLatin1String("speed")) {
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("set_clip_speed")},
            {QStringLiteral("track_id"), m_selectedTrack},
            {QStringLiteral("clip_id"), m_selectedClip},
            {QStringLiteral("speed"), m_clipSpeed ? m_clipSpeed->value() : 1.0},
        });
    } else {
        return false;
    }
    if (!renderProjectPreview(operations, QStringLiteral("live preview"), QStringLiteral("live.png"))) {
        return false;
    }
    ++m_livePreviewCount;
    return true;
}

void MainWindow::maybeShowHoverPreview(const QString &key, const QJsonArray &operations,
                                       const QString &label) {
    if (key.isEmpty() || operations.isEmpty() || m_session.sessionDir().isEmpty() || m_realPlaying) {
        return;
    }
    if (m_hoverPreviewActive && m_hoverPreviewKey == key) {
        return;
    }
    if (renderProjectPreview(operations, label, QStringLiteral("hover.png"))) {
        m_hoverPreviewActive = true;
        m_hoverPreviewKey = key;
    }
}

bool MainWindow::previewColorPresetHover(const QString &name) {
    if (m_selectedClip.isEmpty() || m_selectedTrack.isEmpty()
        || findClip(m_selectedTrack, m_selectedClip).isEmpty()) {
        return false;
    }
    const QJsonObject track = findTrackObject(m_status, m_selectedTrack);
    if (track.value(QStringLiteral("kind")).toString() != QLatin1String("video")) {
        return false;
    }
    for (const ColorPresetDef &preset : kColorPresets) {
        if (name != QLatin1String(preset.name)) {
            continue;
        }
        const QJsonObject grade{
            {QStringLiteral("lift"), QJsonArray{preset.lift[0], preset.lift[1], preset.lift[2]}},
            {QStringLiteral("gamma"), QJsonArray{preset.gamma[0], preset.gamma[1], preset.gamma[2]}},
            {QStringLiteral("gain"), QJsonArray{preset.gain[0], preset.gain[1], preset.gain[2]}},
        };
        const QJsonArray operations{QJsonObject{
            {QStringLiteral("op"), QStringLiteral("set_clip_grade")},
            {QStringLiteral("track_id"), m_selectedTrack},
            {QStringLiteral("clip_id"), m_selectedClip},
            {QStringLiteral("grade"), grade},
        }};
        const QString key = QStringLiteral("color:") + name;
        maybeShowHoverPreview(key, operations,
                              QStringLiteral("preview colour preset %1").arg(name));
        return m_hoverPreviewActive && m_hoverPreviewKey == key;
    }
    return false;
}

bool MainWindow::previewMotionPresetHover(const QString &name) {
    if (m_selectedClip.isEmpty() || m_selectedTrack.isEmpty()
        || findClip(m_selectedTrack, m_selectedClip).isEmpty()) {
        return false;
    }
    const QJsonObject track = findTrackObject(m_status, m_selectedTrack);
    if (track.value(QStringLiteral("kind")).toString() != QLatin1String("video")) {
        return false;
    }
    for (const MotionPresetDef &preset : kMotionPresets) {
        if (name != QLatin1String(preset.name)) {
            continue;
        }
        const QJsonObject motion{
            {QStringLiteral("zoom"), preset.zoom},
            {QStringLiteral("center_x"), preset.centerX},
            {QStringLiteral("center_y"), preset.centerY},
        };
        const QJsonArray operations{QJsonObject{
            {QStringLiteral("op"), QStringLiteral("set_clip_motion")},
            {QStringLiteral("track_id"), m_selectedTrack},
            {QStringLiteral("clip_id"), m_selectedClip},
            {QStringLiteral("motion"), motion},
        }};
        const QString key = QStringLiteral("motion:") + name;
        maybeShowHoverPreview(key, operations,
                              QStringLiteral("preview motion preset %1").arg(name));
        return m_hoverPreviewActive && m_hoverPreviewKey == key;
    }
    return false;
}

bool MainWindow::previewEffectPresetHover(const QString &service, const QJsonObject &params) {
    if (service.trimmed().isEmpty() || m_session.sessionDir().isEmpty()) {
        return false;
    }
    const QString clipId = m_selectedClip;
    const QString trackId = clipId.isEmpty()
        ? (m_timeline ? m_timeline->activeTrack() : QString())
        : m_selectedTrack;
    if (trackId.isEmpty()) {
        return false;
    }
    if (!clipId.isEmpty() && findClip(trackId, clipId).isEmpty()) {
        return false;
    }
    QString effectId;
    for (int n = m_effectCounter + 1; n < m_effectCounter + 100000; ++n) {
        const QString candidate = QStringLiteral("fx-%1-%2").arg(service).arg(n);
        if (!effectIdExists(m_status, candidate)) {
            effectId = candidate;
            break;
        }
    }
    if (effectId.isEmpty()) {
        return false;
    }
    const QJsonObject effect{
        {QStringLiteral("id"), effectId},
        {QStringLiteral("service"), service},
        {QStringLiteral("params"), params},
        {QStringLiteral("keyframe_param"), QJsonValue::Null},
        {QStringLiteral("keyframes"), QJsonArray()},
        {QStringLiteral("disabled"), false},
        {QStringLiteral("in_range"), QJsonValue::Null},
    };
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("add_effect")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("clip_id"), clipId.isEmpty() ? QJsonValue(QJsonValue::Null) : QJsonValue(clipId)},
        {QStringLiteral("effect"), effect},
    }};
    const QString key = QStringLiteral("effect:%1:%2").arg(
        service,
        QString::fromUtf8(QJsonDocument(params).toJson(QJsonDocument::Compact)));
    maybeShowHoverPreview(key, operations, QStringLiteral("preview effect %1").arg(service));
    return m_hoverPreviewActive && m_hoverPreviewKey == key;
}

void MainWindow::clearPresetHoverPreview() {
    if (!m_hoverPreviewActive) {
        return;
    }
    m_hoverPreviewActive = false;
    m_hoverPreviewKey.clear();
    if (!m_realPlaying && !m_session.sessionDir().isEmpty()) {
        loadPreview(m_playhead);
    }
}

bool MainWindow::resetInspectorParam(const QString &rawName) {
    const QString name = rawName.trimmed().toLower();
    if (name.isEmpty() || m_selectedClip.isEmpty() || m_selectedTrack.isEmpty()) {
        return false;
    }
    if (m_inspectorDebounce) {
        m_inspectorDebounce->stop();
    }
    if (m_livePreviewTimer) {
        m_livePreviewTimer->stop();
    }
    m_debounceKind.clear();
    const QJsonObject clip = findClip(m_selectedTrack, m_selectedClip);
    if (clip.isEmpty()) {
        return false;
    }
    const QString trackId = m_selectedTrack;
    const QString clipId = m_selectedClip;
    if (name == QLatin1String("grade") || name == QLatin1String("color")
        || name == QLatin1String("colour")) {
        const QJsonObject neutral{
            {QStringLiteral("lift"), QJsonArray{0.0, 0.0, 0.0}},
            {QStringLiteral("gamma"), QJsonArray{1.0, 1.0, 1.0}},
            {QStringLiteral("gain"), QJsonArray{1.0, 1.0, 1.0}},
        };
        if (colorGradeOfClip(clip) == neutral) {
            refreshColorGrade();
            return true;
        }
        return applySetClipGrade(trackId, clipId, neutral);
    }
    const int dot = name.indexOf(QLatin1Char('.'));
    if (dot > 0) {
        const QString row = name.left(dot);
        const QString channel = name.mid(dot + 1).toUpper();
        const int c = channel == QLatin1String("R") ? 0
            : channel == QLatin1String("G")        ? 1
            : channel == QLatin1String("B")        ? 2
                                                   : -1;
        const int r = row == QLatin1String("lift")  ? 0
            : row == QLatin1String("gamma")         ? 1
            : row == QLatin1String("gain")          ? 2
                                                    : -1;
        if (r >= 0 && c >= 0) {
            const QJsonObject current = colorGradeOfClip(clip);
            QJsonObject grade = current;
            QJsonArray values = grade.value(row).toArray();
            while (values.size() < 3) {
                values.append(r == 0 ? 0.0 : 1.0);
            }
            values.replace(c, r == 0 ? 0.0 : 1.0);
            grade.insert(row, values);
            if (grade == current) {
                refreshColorGrade();
                return true;
            }
            return applySetClipGrade(trackId, clipId, grade);
        }
    }
    if (name == QLatin1String("lift") || name == QLatin1String("gamma")
        || name == QLatin1String("gain")) {
        const QJsonObject current = colorGradeOfClip(clip);
        QJsonObject grade = current;
        const double neutral = name == QLatin1String("lift") ? 0.0 : 1.0;
        grade.insert(name, QJsonArray{neutral, neutral, neutral});
        if (grade == current) {
            refreshColorGrade();
            return true;
        }
        return applySetClipGrade(trackId, clipId, grade);
    }
    if (name == QLatin1String("motion")) {
        const QJsonObject neutral{
            {QStringLiteral("zoom"), 1.0},
            {QStringLiteral("center_x"), 0.5},
            {QStringLiteral("center_y"), 0.5},
        };
        if (motionOfClip(clip) == neutral) {
            refreshMotion();
            return true;
        }
        return applySetClipMotion(trackId, clipId, neutral);
    }
    if (name == QLatin1String("zoom") || name == QLatin1String("center_x")
        || name == QLatin1String("center_y")) {
        const QJsonObject current = motionOfClip(clip);
        QJsonObject motion = current;
        motion.insert(name, name == QLatin1String("zoom") ? 1.0 : 0.5);
        if (motion == current) {
            refreshMotion();
            return true;
        }
        return applySetClipMotion(trackId, clipId, motion);
    }
    if (name == QLatin1String("speed")) {
        if (qAbs(clip.value(QStringLiteral("speed")).toDouble(1.0) - 1.0) < 1e-9) {
            refreshClipSpeed();
            return true;
        }
        return applySetClipSpeed(trackId, clipId, 1.0);
    }
    return false;
}

bool MainWindow::copySelectedClipAttributes(QString *error) {
    if (m_selectedClip.isEmpty() || m_selectedTrack.isEmpty()) {
        if (error) {
            *error = QStringLiteral("select a clip on the timeline first");
        }
        return false;
    }
    const QJsonObject clip = findClip(m_selectedTrack, m_selectedClip);
    if (clip.isEmpty()) {
        if (error) {
            *error = QStringLiteral("the selected clip no longer exists");
        }
        return false;
    }
    QJsonObject copied;
    QJsonArray effects;
    for (const QJsonValue &value : clip.value(QStringLiteral("effects")).toArray()) {
        const QJsonObject fx = value.toObject();
        const QString id = fx.value(QStringLiteral("id")).toString();
        const QString service = fx.value(QStringLiteral("service")).toString();
        const bool builtin = effectIdMatches(id, QStringLiteral("grade-lgg"))
            || effectIdMatches(id, QStringLiteral("motion-qtblend"))
            || effectIdMatches(id, QStringLiteral("grade-lut"))
            || service == QLatin1String("lift_gamma_gain") || service == QLatin1String("qtblend")
            || service == QLatin1String("avfilter.lut3d");
        if (!builtin) {
            effects.append(fx);
        }
    }
    if (!effects.isEmpty()) {
        copied.insert(QStringLiteral("effects"), effects);
    }
    const QJsonObject grade = colorGradeOfClip(clip);
    const auto tripleNeutral = [](const QJsonValue &value, double neutral) {
        const QJsonArray arr = value.toArray();
        for (int i = 0; i < 3; ++i) {
            if (qAbs(arr.at(i).toDouble(neutral) - neutral) > 1e-9) {
                return false;
            }
        }
        return true;
    };
    const bool gradeMoved = !tripleNeutral(grade.value(QStringLiteral("lift")), 0.0)
        || !tripleNeutral(grade.value(QStringLiteral("gamma")), 1.0)
        || !tripleNeutral(grade.value(QStringLiteral("gain")), 1.0);
    if (gradeMoved) {
        copied.insert(QStringLiteral("grade"), grade);
    }
    const QJsonObject motion = motionOfClip(clip);
    const bool motionMoved = qAbs(motion.value(QStringLiteral("zoom")).toDouble(1.0) - 1.0) > 1e-9
        || qAbs(motion.value(QStringLiteral("center_x")).toDouble(0.5) - 0.5) > 1e-9
        || qAbs(motion.value(QStringLiteral("center_y")).toDouble(0.5) - 0.5) > 1e-9;
    if (motionMoved) {
        copied.insert(QStringLiteral("motion"), motion);
    }
    const QString lut = lutPathOfClip(clip);
    if (!lut.isEmpty()) {
        copied.insert(QStringLiteral("lut"), lut);
    }
    const double speed = clip.value(QStringLiteral("speed")).toDouble(1.0);
    if (qAbs(speed - 1.0) > 1e-9) {
        copied.insert(QStringLiteral("speed"), speed);
    }
    if (!copied.contains(QStringLiteral("effects")) && !copied.contains(QStringLiteral("grade"))
        && !copied.contains(QStringLiteral("motion")) && !copied.contains(QStringLiteral("lut"))
        && !copied.contains(QStringLiteral("speed"))) {
        if (error) {
            *error = QStringLiteral("%1 has no effects, grade, motion, LUT or speed to copy")
                         .arg(m_selectedClip);
        }
        return false;
    }
    copied.insert(QStringLiteral("source"),
                  QStringLiteral("%1 on %2").arg(m_selectedClip, m_selectedTrack));
    m_copiedAttributes = copied;
    return true;
}

QJsonArray MainWindow::pasteOperationsFor(const QString &trackId, const QString &clipId,
                                          const QJsonObject &options, QString *error) const {
    QJsonArray operations;
    if (clipId.isEmpty() || trackId.isEmpty()) {
        if (error) {
            *error = QStringLiteral("select a clip to paste onto");
        }
        return operations;
    }
    if (m_copiedAttributes.isEmpty()) {
        if (error) {
            *error = QStringLiteral("copy attributes from a clip first");
        }
        return operations;
    }
    const bool wantEffects = options.value(QStringLiteral("effects")).toBool();
    const bool wantGrade = options.value(QStringLiteral("grade")).toBool();
    const bool wantMotion = options.value(QStringLiteral("motion")).toBool();
    const bool wantLut = options.value(QStringLiteral("lut")).toBool();
    const bool wantSpeed = options.value(QStringLiteral("speed")).toBool();
    if (!wantEffects && !wantGrade && !wantMotion && !wantLut && !wantSpeed) {
        if (error) {
            *error = QStringLiteral("choose at least one attribute to paste");
        }
        return operations;
    }
    const auto fail = [&](const QString &reason) {
        if (error) {
            *error = reason;
        }
        return QJsonArray();
    };
    if (wantEffects) {
        const QJsonArray effects = m_copiedAttributes.value(QStringLiteral("effects")).toArray();
        if (effects.isEmpty()) {
            return fail(QStringLiteral("the copied clip had no effects"));
        }
        int counter = m_effectCounter;
        for (const QJsonValue &value : effects) {
            const QJsonObject source = value.toObject();
            const QString service = source.value(QStringLiteral("service")).toString();
            if (service.isEmpty()) {
                return fail(QStringLiteral("a copied effect has no service"));
            }
            QString effectId;
            for (int n = counter + 1; n < counter + 100000; ++n) {
                const QString candidate = QStringLiteral("fx-%1-%2").arg(service).arg(n);
                if (!effectIdExists(m_status, candidate)) {
                    effectId = candidate;
                    counter = n;
                    break;
                }
            }
            if (effectId.isEmpty()) {
                return fail(QStringLiteral("could not allocate an effect id"));
            }
            const QJsonValue kfParam = source.contains(QStringLiteral("keyframe_param"))
                ? source.value(QStringLiteral("keyframe_param"))
                : QJsonValue(QJsonValue::Null);
            const QJsonValue inRange = source.contains(QStringLiteral("in_range"))
                ? source.value(QStringLiteral("in_range"))
                : QJsonValue(QJsonValue::Null);
            const QJsonObject effect{
                {QStringLiteral("id"), effectId},
                {QStringLiteral("service"), service},
                {QStringLiteral("params"), source.value(QStringLiteral("params")).toObject()},
                {QStringLiteral("keyframe_param"), kfParam},
                {QStringLiteral("keyframes"), source.value(QStringLiteral("keyframes")).toArray()},
                {QStringLiteral("disabled"), source.value(QStringLiteral("disabled")).toBool()},
                {QStringLiteral("in_range"), inRange},
            };
            operations.append(QJsonObject{
                {QStringLiteral("op"), QStringLiteral("add_effect")},
                {QStringLiteral("track_id"), trackId},
                {QStringLiteral("clip_id"), clipId},
                {QStringLiteral("effect"), effect},
            });
        }
    }
    if (wantGrade) {
        const QJsonValue grade = m_copiedAttributes.value(QStringLiteral("grade"));
        if (!grade.isObject()) {
            return fail(QStringLiteral("the copied clip had no colour grade"));
        }
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("set_clip_grade")},
            {QStringLiteral("track_id"), trackId},
            {QStringLiteral("clip_id"), clipId},
            {QStringLiteral("grade"), grade},
        });
    }
    if (wantMotion) {
        const QJsonValue motion = m_copiedAttributes.value(QStringLiteral("motion"));
        if (!motion.isObject()) {
            return fail(QStringLiteral("the copied clip had no motion"));
        }
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("set_clip_motion")},
            {QStringLiteral("track_id"), trackId},
            {QStringLiteral("clip_id"), clipId},
            {QStringLiteral("motion"), motion},
        });
    }
    if (wantLut) {
        const QString lut = m_copiedAttributes.value(QStringLiteral("lut")).toString();
        if (lut.isEmpty()) {
            return fail(QStringLiteral("the copied clip had no LUT"));
        }
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("set_clip_lut")},
            {QStringLiteral("track_id"), trackId},
            {QStringLiteral("clip_id"), clipId},
            {QStringLiteral("path"), lut},
        });
    }
    if (wantSpeed) {
        const QJsonValue speed = m_copiedAttributes.value(QStringLiteral("speed"));
        if (!speed.isDouble()) {
            return fail(QStringLiteral("the copied clip had no speed change"));
        }
        operations.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("set_clip_speed")},
            {QStringLiteral("track_id"), trackId},
            {QStringLiteral("clip_id"), clipId},
            {QStringLiteral("speed"), speed},
        });
    }
    return operations;
}

bool MainWindow::pasteClipAttributesToSelected(const QJsonObject &options, QString *error) {
    if (m_selectedClip.isEmpty() || m_selectedTrack.isEmpty()) {
        if (error) {
            *error = QStringLiteral("select a clip to paste onto");
        }
        return false;
    }
    QString reason;
    const QJsonArray operations = pasteOperationsFor(m_selectedTrack, m_selectedClip, options, &reason);
    if (operations.isEmpty()) {
        if (error) {
            *error = reason.isEmpty() ? QStringLiteral("nothing to paste") : reason;
        }
        return false;
    }
    if (!commitOperations(QStringLiteral("paste attributes onto %1").arg(m_selectedClip),
                          operations, &reason)) {
        if (error) {
            *error = reason;
        }
        return false;
    }
    return true;
}

QString MainWindow::clipTypeKeyForSelection() const {
    if (m_selectedClip.isEmpty() || m_selectedTrack.isEmpty()) {
        return QStringLiteral("video");
    }
    const QJsonObject clip = findClip(m_selectedTrack, m_selectedClip);
    if (clip.isEmpty()) {
        return QStringLiteral("video");
    }
    const QJsonObject track = findTrackObject(m_status, m_selectedTrack);
    const QString kind = track.value(QStringLiteral("kind")).toString();
    if (kind == QLatin1String("audio")) {
        return QStringLiteral("audio");
    }
    if (!clip.value(QStringLiteral("source_id")).isString()) {
        return QStringLiteral("generator");
    }
    const QString sourceId = clip.value(QStringLiteral("source_id")).toString();
    for (const QJsonValue &value : m_status.value(QStringLiteral("sources")).toArray()) {
        const QJsonObject source = value.toObject();
        if (source.value(QStringLiteral("id")).toString() == sourceId) {
            const QString service = source.value(QStringLiteral("service")).toString();
            if (service == QLatin1String("color") || service == QLatin1String("count")
                || service == QLatin1String("kdenlivetitle") || service == QLatin1String("qtext")
                || service == QLatin1String("pango")) {
                return QStringLiteral("generator");
            }
            break;
        }
    }
    return QStringLiteral("video");
}

bool MainWindow::clipSectionCollapsed(const QString &section) const {
    const QString kind = clipTypeKeyForSelection();
    QSettings settings;
    const QString key = QStringLiteral("inspector/clipSection/%1/%2").arg(kind, section);
    if (settings.contains(key)) {
        return settings.value(key).toBool();
    }
    if (section == QLatin1String("ramp")) {
        return true;
    }
    const QJsonObject clip = m_selectedClip.isEmpty()
        ? QJsonObject()
        : findClip(m_selectedTrack, m_selectedClip);
    if (clip.isEmpty()) {
        return true;
    }
    return qAbs(clip.value(QStringLiteral("speed")).toDouble(1.0) - 1.0) < 1e-9;
}

void MainWindow::setClipSectionCollapsed(const QString &section, bool collapsed) {
    QSettings settings;
    const QString key =
        QStringLiteral("inspector/clipSection/%1/%2").arg(clipTypeKeyForSelection(), section);
    settings.setValue(key, collapsed);
    applyClipSectionState();
}

void MainWindow::applyClipSectionState() {
    const bool speedCollapsed = clipSectionCollapsed(QStringLiteral("speed"));
    const bool rampCollapsed = clipSectionCollapsed(QStringLiteral("ramp"));
    if (m_clipSpeedToggle) {
        const QSignalBlocker blocker(m_clipSpeedToggle);
        m_clipSpeedToggle->setChecked(!speedCollapsed);
        m_clipSpeedToggle->setArrowType(speedCollapsed ? Qt::RightArrow : Qt::DownArrow);
    }
    if (m_clipSpeedSection) {
        m_clipSpeedSection->setVisible(!speedCollapsed);
    }
    if (m_clipRampToggle) {
        const QSignalBlocker blocker(m_clipRampToggle);
        m_clipRampToggle->setChecked(!rampCollapsed);
        m_clipRampToggle->setArrowType(rampCollapsed ? Qt::RightArrow : Qt::DownArrow);
    }
    if (m_clipRampSection) {
        m_clipRampSection->setVisible(!rampCollapsed);
    }
}

// ---------------------------------------------------------------------------
// Colour scopes (histogram / waveform / vectorscope on a rendered frame)

void MainWindow::refreshScopes() {
    if (!m_scopeWidget || !m_scopeInfo) {
        return;
    }
    if (m_session.sessionDir().isEmpty()) {
        m_scopeWidget->setReport(QJsonObject());
        m_scopeInfo->setText(QStringLiteral("Open a session to measure scopes"));
        return;
    }
    const QJsonObject params{
        {QStringLiteral("frame"), m_playhead},
        {QStringLiteral("width"), 480},
    };
    const RpcReply reply = m_session.rpc().call(QStringLiteral("media.scopes"), params);
    if (!reply.ok) {
        m_scopeWidget->setReport(QJsonObject());
        m_scopeInfo->setText(QStringLiteral("Scopes failed: %1").arg(reply.error));
        return;
    }
    const QJsonObject report = reply.result.toObject();
    m_scopeWidget->setReport(report);
    m_scopeInfo->setText(
        QStringLiteral("Frame %1  -  %2x%3  -  mean luma %4 (%5..%6)\n"
                       "Mean RGB %7 / %8 / %9")
            .arg(report.value(QStringLiteral("frame")).toInt())
            .arg(report.value(QStringLiteral("width")).toInt())
            .arg(report.value(QStringLiteral("height")).toInt())
            .arg(report.value(QStringLiteral("mean_luma")).toDouble(), 0, 'f', 1)
            .arg(report.value(QStringLiteral("min_luma")).toInt())
            .arg(report.value(QStringLiteral("max_luma")).toInt())
            .arg(report.value(QStringLiteral("mean_rgb")).toArray().at(0).toDouble(), 0, 'f', 1)
            .arg(report.value(QStringLiteral("mean_rgb")).toArray().at(1).toDouble(), 0, 'f', 1)
            .arg(report.value(QStringLiteral("mean_rgb")).toArray().at(2).toDouble(), 0, 'f', 1));
}

// ---------------------------------------------------------------------------
// Audio mixer (per-track fader, pan and mute)

void MainWindow::refreshMixer() {
    if (!m_mixerRows) {
        return;
    }
    QStringList audioIds;
    QHash<QString, QJsonObject> tracksById;
    for (const QJsonValue &value : m_status.value(QStringLiteral("tracks")).toArray()) {
        const QJsonObject track = value.toObject();
        if (track.value(QStringLiteral("kind")).toString() == QStringLiteral("audio")) {
            const QString id = track.value(QStringLiteral("id")).toString();
            audioIds.append(id);
            tracksById.insert(id, track);
        }
    }
    if (audioIds != m_mixerTrackIds) {
        while (QLayoutItem *item = m_mixerRows->takeAt(0)) {
            if (QWidget *widget = item->widget()) {
                widget->deleteLater();
            }
            delete item;
        }
        m_mixGain.clear();
        m_mixPan.clear();
        m_mixMute.clear();
        m_mixerRowWidgets.clear();
        m_mixerTrackIds = audioIds;
        if (audioIds.isEmpty()) {
            auto *empty = new QLabel(QStringLiteral("No audio tracks in this project"), m_mixerHost);
            empty->setObjectName(QStringLiteral("hintLabel"));
            m_mixerRows->addWidget(empty);
        }
        for (const QString &id : audioIds) {
            auto *row = new QWidget(m_mixerHost);
            auto *rowLayout = new QHBoxLayout(row);
            rowLayout->setContentsMargins(0, 0, 0, 0);
            rowLayout->setSpacing(4);
            auto *name = new QLabel(id.toUpper(), row);
            name->setMinimumWidth(26);
            auto *gain = new QDoubleSpinBox(row);
            gain->setObjectName(QStringLiteral("mixGain_%1").arg(id));
            gain->setRange(-60.0, 24.0);
            gain->setDecimals(1);
            gain->setSingleStep(1.0);
            gain->setSuffix(QStringLiteral(" dB"));
            gain->setToolTip(QStringLiteral("Track fader in decibels (0 dB = unity)"));
            gain->setKeyboardTracking(false);
            auto *pan = new QDoubleSpinBox(row);
            pan->setObjectName(QStringLiteral("mixPan_%1").arg(id));
            pan->setRange(-1.0, 1.0);
            pan->setDecimals(2);
            pan->setSingleStep(0.05);
            pan->setToolTip(QStringLiteral("Track pan: -1 = hard left, 0 = centre, +1 = hard right"));
            pan->setKeyboardTracking(false);
            auto *mute = new QCheckBox(QStringLiteral("Mute"), row);
            mute->setObjectName(QStringLiteral("mixMute_%1").arg(id));
            mute->setToolTip(QStringLiteral("Mute this audio track"));
            rowLayout->addWidget(name);
            rowLayout->addWidget(gain, 1);
            rowLayout->addWidget(pan, 1);
            rowLayout->addWidget(mute);
            m_mixerRows->addWidget(row);
            m_mixerRowWidgets.append(row);
            m_mixGain.insert(id, gain);
            m_mixPan.insert(id, pan);
            m_mixMute.insert(id, mute);
            connect(gain, QOverload<double>::of(&QDoubleSpinBox::valueChanged), this,
                    [this, id](double value) {
                        const QDoubleSpinBox *panBox = m_mixPan.value(id, nullptr);
                        applySetTrackMix(id, value, panBox ? panBox->value() : 0.0);
                    });
            connect(pan, QOverload<double>::of(&QDoubleSpinBox::valueChanged), this,
                    [this, id](double value) {
                        const QDoubleSpinBox *gainBox = m_mixGain.value(id, nullptr);
                        applySetTrackMix(id, gainBox ? gainBox->value() : 0.0, value);
                    });
            connect(mute, &QCheckBox::toggled, this, [this, id](bool checked) {
                applySetTrackMute(id, checked);
            });
        }
        if (!audioIds.isEmpty()) {
            m_mixerRows->addStretch(1);
        }
    }
    const QJsonObject mixMap = m_status.value(QStringLiteral("track_mix")).toObject();
    for (const QString &id : audioIds) {
        const QJsonObject mix = mixMap.value(id).toObject();
        const double gainDb = mix.value(QStringLiteral("gain_db")).toDouble(0.0);
        const double panValue = mix.value(QStringLiteral("pan")).toDouble(0.0);
        const bool muted = tracksById.value(id).value(QStringLiteral("muted")).toBool();
        if (QDoubleSpinBox *box = m_mixGain.value(id, nullptr)) {
            const QSignalBlocker blocker(box);
            box->setValue(gainDb);
        }
        if (QDoubleSpinBox *box = m_mixPan.value(id, nullptr)) {
            const QSignalBlocker blocker(box);
            box->setValue(panValue);
        }
        if (QCheckBox *box = m_mixMute.value(id, nullptr)) {
            const QSignalBlocker blocker(box);
            box->setChecked(muted);
        }
    }
}

bool MainWindow::applySetTrackMix(const QString &trackId, double gainDb, double pan) {
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_track_mix")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("gain_db"), gainDb},
        {QStringLiteral("pan"), pan},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("mix track %1").arg(trackId), operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Mixer change rejected: %1").arg(error), 8000);
        return false;
    }
    statusBar()->showMessage(QStringLiteral("Track %1 fader %2 dB, pan %3")
                                 .arg(trackId)
                                 .arg(gainDb, 0, 'f', 1)
                                 .arg(pan, 0, 'f', 2),
                             4000);
    return true;
}

bool MainWindow::applySetTrackMute(const QString &trackId, bool muted) {
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_track_state")},
        {QStringLiteral("track_id"), trackId},
        {QStringLiteral("muted"), muted},
    }};
    QString error;
    if (!commitOperations(QStringLiteral("%1 track %2")
                              .arg(muted ? QStringLiteral("mute") : QStringLiteral("unmute"), trackId),
                          operations, &error)) {
        statusBar()->showMessage(QStringLiteral("Track change rejected: %1").arg(error), 8000);
        return false;
    }
    statusBar()->showMessage(QStringLiteral("Track %1 muted: %2")
                                 .arg(trackId, muted ? QStringLiteral("on") : QStringLiteral("off")),
                             4000);
    m_previewTimer.start();
    return true;
}

// ---------------------------------------------------------------------------
// Save, render, control plane, view & transport

void MainWindow::saveAs() {
    saveAsInteractive();
}

bool MainWindow::isDirty() const {
    if (m_readOnly || m_session.sessionDir().isEmpty() || m_savedRevision < 0) {
        return false;
    }
    return m_status.value(QStringLiteral("revision")).toInt(-1) != m_savedRevision;
}

bool MainWindow::saveAsInteractive() {
    if (m_session.sessionDir().isEmpty()) {
        return false;
    }
    const QString suggested = m_savedPath.isEmpty()
        ? m_session.sessionDir() + QStringLiteral("/project.kdenlive")
        : m_savedPath;
    const QString path = QFileDialog::getSaveFileName(this, QStringLiteral("Save Kdenlive Project"),
                                                      suggested,
                                                      QStringLiteral("Kdenlive Project (*.kdenlive)"));
    if (path.isEmpty()) {
        return false;
    }
    QString error;
    if (!saveProjectTo(path, &error)) {
        QMessageBox::warning(this, QStringLiteral("Save Project"), error);
        return false;
    }
    return true;
}

bool MainWindow::saveProjectTo(const QString &path, QString *error) {
    if (m_session.sessionDir().isEmpty() || path.trimmed().isEmpty()) {
        if (error) {
            *error = QStringLiteral("No session is open.");
        }
        return false;
    }
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("session.save"), QJsonObject{{QStringLiteral("out"), path}});
    if (!reply.ok) {
        if (error) {
            *error = reply.error;
        }
        return false;
    }
    const QJsonObject saved = reply.result.toObject();
    m_savedPath = saved.value(QStringLiteral("output")).toString(path);
    const int revision = saved.value(QStringLiteral("revision")).toInt(m_savedRevision);
    if (revision >= 0) {
        m_savedRevision = revision;
    }
    m_lastSaveTime = QTime::currentTime().toString(QStringLiteral("HH:mm:ss"));
    updateSaveStateLabel();
    statusBar()->showMessage(QStringLiteral("Saved %1 (revision %2, %3 bytes)")
                                 .arg(m_savedPath)
                                 .arg(saved.value(QStringLiteral("revision")).toInt())
                                 .arg(saved.value(QStringLiteral("bytes")).toInteger()),
                             6000);
    return true;
}

void MainWindow::exportEdl() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString suggested = m_session.sessionDir() + QStringLiteral("/timeline.edl");
    const QString path = QFileDialog::getSaveFileName(
        this, QStringLiteral("Export CMX3600 EDL"), suggested,
        QStringLiteral("EDL files (*.edl);;All files (*)"));
    if (path.isEmpty()) {
        return;
    }
    const QJsonObject result = exportEdlTo(path, QString());
    if (result.isEmpty()) {
        return;
    }
    const QJsonArray warnings = result.value(QStringLiteral("warnings")).toArray();
    QString message = QStringLiteral("Exported %1 EDL event(s) to %2")
                          .arg(result.value(QStringLiteral("events")).toInt())
                          .arg(result.value(QStringLiteral("output")).toString());
    if (!warnings.isEmpty()) {
        message += QStringLiteral(" (%1 warning(s))").arg(warnings.size());
    }
    statusBar()->showMessage(message, 6000);
}

QJsonObject MainWindow::exportEdlTo(const QString &outPath, const QString &title) {
    if (m_session.sessionDir().isEmpty() || outPath.trimmed().isEmpty()) {
        return QJsonObject();
    }
    QJsonObject params{{QStringLiteral("out"), outPath}};
    if (!title.trimmed().isEmpty()) {
        params.insert(QStringLiteral("title"), title);
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("edl.export"), params);
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("EDL export failed: %1").arg(reply.error), 8000);
        return QJsonObject();
    }
    return reply.result.toObject();
}

void MainWindow::importEdl() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString path = QFileDialog::getOpenFileName(
        this, QStringLiteral("Import CMX3600 EDL"), importDir(QStringLiteral("edl")),
        QStringLiteral("EDL files (*.edl);;All files (*)"));
    if (path.isEmpty()) {
        return;
    }
    rememberImportDir(QStringLiteral("edl"), path);
    const QJsonObject result = importEdlFile(path, QString());
    if (result.isEmpty()) {
        return;
    }
    const QJsonArray warnings = result.value(QStringLiteral("warnings")).toArray();
    QString message = QStringLiteral("Imported %1 EDL event(s) (%2 skipped)")
                          .arg(result.value(QStringLiteral("events")).toInt())
                          .arg(result.value(QStringLiteral("skipped")).toInt());
    if (!warnings.isEmpty()) {
        message += QStringLiteral(" (%1 warning(s))").arg(warnings.size());
    }
    statusBar()->showMessage(message, 6000);
}

QJsonObject MainWindow::importEdlFile(const QString &path, const QString &label) {
    if (m_session.sessionDir().isEmpty() || path.trimmed().isEmpty()) {
        return QJsonObject();
    }
    if (m_readOnly) {
        statusBar()->showMessage(
            QStringLiteral("EDL import rejected: session is open read-only"), 6000);
        return QJsonObject();
    }
    QJsonObject params{{QStringLiteral("path"), path}};
    if (!label.trimmed().isEmpty()) {
        params.insert(QStringLiteral("label"), label);
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("edl.import"), params);
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("EDL import failed: %1").arg(reply.error), 8000);
        refreshAll(false);
        return QJsonObject();
    }
    refreshAll(false);
    return reply.result.toObject();
}

void MainWindow::importFcpxml() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString path = QFileDialog::getOpenFileName(
        this, QStringLiteral("Import FCPXML"), importDir(QStringLiteral("fcpxml")),
        QStringLiteral("FCPXML files (*.fcpxml *.xml);;All files (*)"));
    if (path.isEmpty()) {
        return;
    }
    rememberImportDir(QStringLiteral("fcpxml"), path);
    const QJsonObject result = importFcpxmlFile(path, QString());
    if (result.isEmpty()) {
        return;
    }
    const QJsonArray warnings = result.value(QStringLiteral("warnings")).toArray();
    QString message = QStringLiteral("Imported %1 FCPXML clip(s) (%2 skipped)")
                          .arg(result.value(QStringLiteral("clips")).toInt())
                          .arg(result.value(QStringLiteral("skipped")).toInt());
    if (!warnings.isEmpty()) {
        message += QStringLiteral(" (%1 warning(s))").arg(warnings.size());
    }
    statusBar()->showMessage(message, 6000);
}

QJsonObject MainWindow::importFcpxmlFile(const QString &path, const QString &label) {
    if (m_session.sessionDir().isEmpty() || path.trimmed().isEmpty()) {
        return QJsonObject();
    }
    if (m_readOnly) {
        statusBar()->showMessage(
            QStringLiteral("FCPXML import rejected: session is open read-only"), 6000);
        return QJsonObject();
    }
    QJsonObject params{{QStringLiteral("path"), path}};
    if (!label.trimmed().isEmpty()) {
        params.insert(QStringLiteral("label"), label);
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("fcpxml.import"), params);
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("FCPXML import failed: %1").arg(reply.error), 8000);
        refreshAll(false);
        return QJsonObject();
    }
    refreshAll(false);
    return reply.result.toObject();
}
void MainWindow::exportFcpxml() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString suggested = m_session.sessionDir() + QStringLiteral("/timeline.fcpxml");
    const QString path = QFileDialog::getSaveFileName(
        this, QStringLiteral("Export FCPXML"), suggested,
        QStringLiteral("FCPXML files (*.fcpxml);;All files (*)"));
    if (path.isEmpty()) {
        return;
    }
    const QJsonObject result = exportFcpxmlTo(path, QString());
    if (result.isEmpty()) {
        return;
    }
    const QJsonArray warnings = result.value(QStringLiteral("warnings")).toArray();
    QString message = QStringLiteral("Exported FCPXML (%1 clip(s)) to %2")
                          .arg(result.value(QStringLiteral("clips")).toInt())
                          .arg(result.value(QStringLiteral("output")).toString());
    if (!warnings.isEmpty()) {
        message += QStringLiteral(" (%1 warning(s))").arg(warnings.size());
    }
    statusBar()->showMessage(message, 6000);
}

QJsonObject MainWindow::exportFcpxmlTo(const QString &outPath, const QString &title) {
    if (m_session.sessionDir().isEmpty() || outPath.trimmed().isEmpty()) {
        return QJsonObject();
    }
    QJsonObject params{{QStringLiteral("out"), outPath}};
    if (!title.trimmed().isEmpty()) {
        params.insert(QStringLiteral("title"), title);
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("fcpxml.export"), params);
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("FCPXML export failed: %1").arg(reply.error), 8000);
        return QJsonObject();
    }
    return reply.result.toObject();
}

void MainWindow::newProjectFromTemplate(const QString &templateId, const QString &templateLabel) {
    const QString sessionsRoot = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation)
        + QStringLiteral("/sessions");
    QDir().mkpath(sessionsRoot);
    const QString stamp = QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss"));
    const QString sessionDir = sessionsRoot + QStringLiteral("/%1-%2").arg(templateId, stamp);
    QString error;
    if (!SessionHost::createSessionFromTemplate(m_widevideoExe, templateId, templateLabel, sessionDir,
                                                &error)) {
        QMessageBox::warning(this, QStringLiteral("New Project from Template"), error);
        return;
    }
    if (!openSession(sessionDir, &error)) {
        QMessageBox::warning(this, QStringLiteral("New Project from Template"), error);
        return;
    }
    statusBar()->showMessage(QStringLiteral("New project from template: %1").arg(templateLabel), 6000);
}

void MainWindow::copyStyleFromReference() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString path = QFileDialog::getOpenFileName(
        this, QStringLiteral("Copy Style from Reference Project"),
        importDir(QStringLiteral("reference")),
        QStringLiteral("Kdenlive projects (*.kdenlive);;All files (*)"));
    if (path.isEmpty()) {
        return;
    }
    rememberImportDir(QStringLiteral("reference"), path);
    applyStyleFromReference(path);
}

bool MainWindow::applyStyleParams(const QJsonObject &params) {
    if (m_session.sessionDir().isEmpty()) {
        return false;
    }
    if (m_readOnly) {
        statusBar()->showMessage(QStringLiteral("Style rejected: session is open read-only"), 6000);
        return false;
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("style.apply"), params);
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("Style rejected: %1").arg(reply.error), 8000);
        refreshAll(false);
        return false;
    }
    const QJsonObject result = reply.result.toObject();
    const QJsonObject info = result.value(QStringLiteral("template")).toObject();
    const QString label = info.value(QStringLiteral("label")).toString(
        info.value(QStringLiteral("name")).toString());
    const int grades = result.value(QStringLiteral("grades")).toInt();
    const int motions = result.value(QStringLiteral("motions")).toInt();
    refreshAll(false);
    const QJsonObject outcome = result.value(QStringLiteral("outcome")).toObject();
    if (outcome.value(QStringLiteral("status")).toString() == QStringLiteral("pending_approval")) {
        const QString approvalId = outcome.value(QStringLiteral("approval")).toObject()
                                       .value(QStringLiteral("id")).toString();
        statusBar()->showMessage(
            QStringLiteral("Queued for approval %1: style template %2").arg(approvalId, label), 6000);
    } else {
        statusBar()->showMessage(
            QStringLiteral("Applied style %1: %2 grade(s), %3 motion(s)").arg(label).arg(grades).arg(motions),
            6000);
    }
    return true;
}

bool MainWindow::applyStyleTemplate(const QString &name) {
    return applyStyleParams(QJsonObject{{QStringLiteral("template"), name}});
}

bool MainWindow::applyStyleFromReference(const QString &path) {
    return applyStyleParams(QJsonObject{{QStringLiteral("reference"), path}});
}

void MainWindow::recutFromReference() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString path = QFileDialog::getOpenFileName(
        this, QStringLiteral("Re-cut to Reference Pacing"),
        importDir(QStringLiteral("reference")),
        QStringLiteral("Kdenlive projects (*.kdenlive);;All files (*)"));
    if (path.isEmpty()) {
        return;
    }
    rememberImportDir(QStringLiteral("reference"), path);
    applyRecutParams(QJsonObject{{QStringLiteral("reference"), path}});
}

bool MainWindow::applyRecutTemplate(const QString &name) {
    return applyRecutParams(QJsonObject{{QStringLiteral("template"), name}});
}

bool MainWindow::applyRecutParams(const QJsonObject &params) {
    if (m_session.sessionDir().isEmpty()) {
        return false;
    }
    if (m_readOnly) {
        statusBar()->showMessage(QStringLiteral("Re-cut rejected: session is open read-only"), 6000);
        return false;
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("style.recut"), params);
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("Re-cut rejected: %1").arg(reply.error), 8000);
        refreshAll(false);
        return false;
    }
    const QJsonObject result = reply.result.toObject();
    const int shots = result.value(QStringLiteral("shots")).toInt();
    const QString track = result.value(QStringLiteral("track_id")).toString();
    const bool newTrack = result.value(QStringLiteral("new_track")).toBool();
    const int grades = result.value(QStringLiteral("grades")).toInt();
    const int motions = result.value(QStringLiteral("motions")).toInt();
    const int sources = result.value(QStringLiteral("sources_used")).toInt();
    refreshAll(false);
    const QJsonObject outcome = result.value(QStringLiteral("outcome")).toObject();
    if (outcome.value(QStringLiteral("status")).toString() == QStringLiteral("pending_approval")) {
        const QString approvalId = outcome.value(QStringLiteral("approval")).toObject()
                                       .value(QStringLiteral("id")).toString();
        statusBar()->showMessage(
            QStringLiteral("Queued for approval %1: auto re-cut %2 shot(s) on %3")
                .arg(approvalId).arg(shots).arg(track),
            6000);
    } else {
        statusBar()->showMessage(
            QStringLiteral("Re-cut %1 shot(s) on %2%3: %4 source(s), %5 grade(s), %6 motion(s)")
                .arg(shots).arg(track, newTrack ? QStringLiteral(" (new)") : QString())
                .arg(sources).arg(grades).arg(motions),
            6000);
    }
    return true;
}

QString MainWindow::renderSetting(const QString &key, const QString &fallback) const {
    QSettings settings;
    const auto decode = [&key](const QString &value) {
        if (key == QLatin1String("preset") && value == QLatin1String("custom")) {
            return QString();
        }
        return value;
    };
    if (!m_session.sessionDir().isEmpty()) {
        const QString hash = QString::fromLatin1(QCryptographicHash::hash(
            QDir(m_session.sessionDir()).absolutePath().toUtf8(), QCryptographicHash::Sha1).toHex());
        const QString projectKey =
            QStringLiteral("render/projects/%1/%2").arg(hash, key);
        if (settings.contains(projectKey)) {
            return decode(settings.value(projectKey).toString());
        }
    }
    const QString globalKey = key == QLatin1String("preset")
        ? QStringLiteral("render/lastPreset")
        : QStringLiteral("render/lastFolder");
    if (settings.contains(globalKey)) {
        return decode(settings.value(globalKey).toString());
    }
    return fallback;
}

void MainWindow::rememberRenderParams(const QJsonObject &params) {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString out = params.value(QStringLiteral("out")).toString().trimmed();
    if (out.isEmpty()) {
        return;
    }
    const QString preset = params.value(QStringLiteral("preset_id")).toString().isEmpty()
        ? QStringLiteral("custom")
        : params.value(QStringLiteral("preset_id")).toString();
    const QString folder = QFileInfo(out).absolutePath();
    const QString hash = QString::fromLatin1(QCryptographicHash::hash(
        QDir(m_session.sessionDir()).absolutePath().toUtf8(), QCryptographicHash::Sha1).toHex());
    QSettings settings;
    settings.setValue(QStringLiteral("render/lastPreset"), preset);
    settings.setValue(QStringLiteral("render/lastFolder"), folder);
    settings.setValue(QStringLiteral("render/projects/%1/preset").arg(hash), preset);
    settings.setValue(QStringLiteral("render/projects/%1/folder").arg(hash), folder);
    settings.sync();
}

void MainWindow::configureRenderDialog(RenderDialog &dialog) const {
    const QJsonObject profile = m_status.value(QStringLiteral("profile")).toObject();
    const int width = profile.value(QStringLiteral("width")).toInt(1920);
    const int height = profile.value(QStringLiteral("height")).toInt(1080);
    const QJsonObject rate = profile.value(QStringLiteral("frame_rate")).toObject();
    const int num = rate.value(QStringLiteral("num")).toInt(25);
    const int den = qMax(1, rate.value(QStringLiteral("den")).toInt(1));
    dialog.setEstimateProfile(qMax(1, qRound(static_cast<double>(num) / den)), width, height);
}

void MainWindow::renderRange() {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const int duration = qMax(1, m_status.value(QStringLiteral("duration_frames")).toInt());
    const QJsonValue zoneValue = m_status.value(QStringLiteral("zone"));
    const QJsonObject zone = zoneValue.isObject() ? zoneValue.toObject() : QJsonObject();
    const bool hasZone = zone.contains(QStringLiteral("start")) && zone.value(QStringLiteral("duration")).toInt() > 0;
    QString folder = renderSetting(QStringLiteral("folder"));
    if (folder.isEmpty() || !QDir(folder).exists()) {
        folder = m_session.sessionDir();
    }
    const QString suggested = QDir(folder).filePath(QStringLiteral("render.mp4"));
    QJsonArray presets;
    const RpcReply presetsReply = m_session.rpc().call(QStringLiteral("render.presets"));
    if (presetsReply.ok) {
        presets = presetsReply.result.toObject().value(QStringLiteral("presets")).toArray();
    }
    QJsonObject initial;
    const QString presetId = renderSetting(QStringLiteral("preset"));
    if (!presetId.isEmpty()) {
        initial.insert(QStringLiteral("preset_id"), presetId);
    }
    RenderDialog dialog(suggested, duration, hasZone, zone.value(QStringLiteral("start")).toInt(),
                        zone.value(QStringLiteral("duration")).toInt(), m_playhead, this, presets,
                        initial);
    configureRenderDialog(dialog);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    const QJsonObject params = dialog.params();
    rememberRenderParams(params);
    renderWith(dialog.method(), params);
}

QJsonObject MainWindow::renderWith(const QString &method, const QJsonObject &params) {
    if (m_session.sessionDir().isEmpty()) {
        return QJsonObject();
    }
    stopPlayback();
    QApplication::setOverrideCursor(Qt::WaitCursor);
    const RpcReply reply = m_session.rpc().call(method, params);
    QApplication::restoreOverrideCursor();
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("Render failed: %1").arg(reply.error), 10000);
        return QJsonObject();
    }
    const QJsonObject result = reply.result.toObject();
    if (result.value(QStringLiteral("status")).toString() == QStringLiteral("pending_approval")) {
        const QString id = result.value(QStringLiteral("approval")).toObject().value(QStringLiteral("id")).toString();
        refreshAll(false);
        statusBar()->showMessage(QStringLiteral("Render queued for approval %1").arg(id), 8000);
        return result;
    }
    if (result.value(QStringLiteral("status")).toString() == QStringLiteral("queued")) {
        refreshQueue();
        showInspectorTab(QStringLiteral("Render Queue"));
        const QJsonObject job = result.value(QStringLiteral("job")).toObject();
        const QString verb = method == QLatin1String("render.update")
            ? QStringLiteral("Updated")
            : QStringLiteral("Queued");
        statusBar()->showMessage(
            QStringLiteral("%1 %2: %3 (%4 + %5 frames)")
                .arg(verb, job.value(QStringLiteral("id")).toString(),
                     job.value(QStringLiteral("label")).toString())
                .arg(job.value(QStringLiteral("start")).toInt())
                .arg(job.value(QStringLiteral("frames")).toInt()),
            8000);
        return result;
    }
    statusBar()->showMessage(QStringLiteral("Rendered %1 frame(s) from frame %2 → %3 (%4 bytes)")
                                 .arg(result.value(QStringLiteral("frames")).toInt())
                                 .arg(result.value(QStringLiteral("start")).toInt())
                                 .arg(result.value(QStringLiteral("output")).toString())
                                 .arg(result.value(QStringLiteral("output_bytes")).toInteger()),
                             8000);
    return result;
}

void MainWindow::onModeChanged(int index) {
    if (m_session.sessionDir().isEmpty() || index < 0) {
        return;
    }
    const QString mode = m_modeCombo->itemText(index);
    if (mode == m_status.value(QStringLiteral("mode")).toString()) {
        return;
    }
    setSessionMode(mode);
}

void MainWindow::setSessionMode(const QString &mode) {
    if (m_session.sessionDir().isEmpty()) {
        return;
    }
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("session.mode"), QJsonObject{{QStringLiteral("mode"), mode}});
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("Mode change failed: %1").arg(reply.error), 6000);
        refreshAll(false);
        return;
    }
    const QJsonObject result = reply.result.toObject();
    refreshAll(false);
    statusBar()->showMessage(QStringLiteral("AI mode: %1 (was %2)")
                                 .arg(result.value(QStringLiteral("mode")).toString(),
                                      result.value(QStringLiteral("previous")).toString()),
                             4000);
}

void MainWindow::approveSelected() {
    const QListWidgetItem *item = m_approvalsList->currentItem();
    if (!item) {
        statusBar()->showMessage(QStringLiteral("Select a pending approval first"), 4000);
        return;
    }
    const QString id = item->data(Qt::UserRole).toString();
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("approval.approve"),
        QJsonObject{{QStringLiteral("id"), id}, {QStringLiteral("actor"), QStringLiteral("shell")}});
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("Approve failed: %1").arg(reply.error), 8000);
        refreshAll(false);
        return;
    }
    refreshAll(false);
    statusBar()->showMessage(QStringLiteral("Approved %1").arg(id), 4000);
    m_previewTimer.start();
}

void MainWindow::rejectSelected() {
    const QListWidgetItem *item = m_approvalsList->currentItem();
    if (!item) {
        statusBar()->showMessage(QStringLiteral("Select a pending approval first"), 4000);
        return;
    }
    const QString id = item->data(Qt::UserRole).toString();
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("approval.reject"),
        QJsonObject{{QStringLiteral("id"), id}, {QStringLiteral("actor"), QStringLiteral("shell")}});
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("Reject failed: %1").arg(reply.error), 8000);
        refreshAll(false);
        return;
    }
    refreshAll(false);
    statusBar()->showMessage(QStringLiteral("Rejected %1").arg(id), 4000);
}

void MainWindow::zoomIn() {
    m_timeline->zoomBy(1.5);
}

void MainWindow::zoomOut() {
    m_timeline->zoomBy(1.0 / 1.5);
}

void MainWindow::zoomFit() {
    m_timeline->resetZoom();
}

void MainWindow::stepFrames(int delta) {
    const int duration = m_status.value(QStringLiteral("duration_frames")).toInt();
    const int next = qBound(0, m_playhead + delta, qMax(0, duration));
    if (next == m_playhead) {
        return;
    }
    m_timeline->setPlayhead(next);
    onPlayheadChanged(next);
}

void MainWindow::loadMeterLevels(const QJsonObject &levels) {
    clearMeter();
    const QJsonArray peak = levels.value(QStringLiteral("peak")).toArray();
    const QJsonArray rms = levels.value(QStringLiteral("rms")).toArray();
    const int count = qMin(peak.size(), rms.size());
    if (count <= 0) {
        return;
    }
    m_meterPeakLeft.reserve(count);
    m_meterPeakRight.reserve(count);
    m_meterRmsLeft.reserve(count);
    m_meterRmsRight.reserve(count);
    for (int i = 0; i < count; ++i) {
        const QJsonArray p = peak.at(i).toArray();
        const QJsonArray r = rms.at(i).toArray();
        const float pl = static_cast<float>(p.at(0).toDouble());
        const float pr = static_cast<float>(p.at(1).toDouble());
        m_meterPeakLeft.append(pl);
        m_meterPeakRight.append(pr);
        m_meterRmsLeft.append(static_cast<float>(r.at(0).toDouble()));
        m_meterRmsRight.append(static_cast<float>(r.at(1).toDouble()));
        m_meterPeakMax = qMax(m_meterPeakMax, qMax(pl, pr));
    }
    m_meterBuckets = m_meterPeakLeft.size();
}

void MainWindow::applyMeterAt(double elapsedMs) {
    if (!m_audioMeter) {
        return;
    }
    if (m_meterBuckets <= 0) {
        m_audioMeter->clearLevels();
        return;
    }
    const double fraction = m_playChunkDurationMs > 0.0 ? elapsedMs / m_playChunkDurationMs : 0.0;
    const int index = qBound(0, static_cast<int>(fraction * m_meterBuckets), m_meterBuckets - 1);
    m_audioMeter->setLevels(m_meterPeakLeft.at(index), m_meterPeakRight.at(index),
                            m_meterRmsLeft.at(index), m_meterRmsRight.at(index));
}

void MainWindow::clearMeter() {
    m_meterBuckets = 0;
    m_meterPeakMax = 0.0f;
    m_meterPeakLeft.clear();
    m_meterPeakRight.clear();
    m_meterRmsLeft.clear();
    m_meterRmsRight.clear();
    m_playChunkDurationMs = 0.0;
    if (m_audioMeter) {
        m_audioMeter->clearLevels();
    }
}

float MainWindow::meterCurrentPeak() const {
    return m_audioMeter ? m_audioMeter->currentPeak() : 0.0f;
}

// ---------------------------------------------------------------------------
// FCP-style Library favorites + keywords

QJsonObject MainWindow::sourceMetadata(const QString &sourceId) const {
    const QJsonObject source = sourceById(sourceId);
    if (source.isEmpty()) {
        return QJsonObject();
    }
    const QJsonObject extra = source.value(QStringLiteral("extra")).toObject();
    const QStringList keywords =
        Library::parseKeywords(extra.value(QStringLiteral("widevideo:keywords")).toString());
    QJsonArray keywordArray;
    for (const QString &keyword : keywords) {
        keywordArray.append(keyword);
    }
    return QJsonObject{
        {QStringLiteral("favorite"), Library::favoriteFromExtra(extra)},
        {QStringLiteral("keywords"), keywordArray},
        {QStringLiteral("keywords_text"), Library::encodeKeywords(keywords)},
    };
}

bool MainWindow::applySourceMetadata(const QString &sourceId, bool favorite,
                                     const QStringList &keywords, QString *error) {
    if (sourceId.isEmpty() || sourceById(sourceId).isEmpty()) {
        if (error) {
            *error = QStringLiteral("no such library source");
        }
        return false;
    }
    QStringList normalized;
    const QString reason = Library::normalizeKeywords(keywords, &normalized);
    if (!reason.isEmpty()) {
        if (error) {
            *error = reason;
        }
        return false;
    }
    QJsonArray keywordArray;
    for (const QString &keyword : normalized) {
        keywordArray.append(keyword);
    }
    const QJsonArray operations{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_source_metadata")},
        {QStringLiteral("source_id"), sourceId},
        {QStringLiteral("favorite"), favorite},
        {QStringLiteral("keywords"), keywordArray},
    }};
    return commitOperations(QStringLiteral("set library metadata for %1").arg(sourceId), operations,
                            error);
}

bool MainWindow::setSourceFavorite(const QString &sourceId, bool favorite) {
    const QJsonObject metadata = sourceMetadata(sourceId);
    if (metadata.isEmpty()) {
        return false;
    }
    QStringList keywords;
    for (const QJsonValue &value : metadata.value(QStringLiteral("keywords")).toArray()) {
        keywords.append(value.toString());
    }
    QString error;
    const bool ok = applySourceMetadata(sourceId, favorite, keywords, &error);
    if (!ok) {
        statusBar()->showMessage(QStringLiteral("Favorite update failed: %1").arg(error), 6000);
    }
    return ok;
}

bool MainWindow::setSourceKeywords(const QString &sourceId, const QStringList &keywords) {
    const QJsonObject metadata = sourceMetadata(sourceId);
    if (metadata.isEmpty()) {
        return false;
    }
    QString error;
    const bool ok = applySourceMetadata(sourceId, metadata.value(QStringLiteral("favorite")).toBool(),
                                        keywords, &error);
    if (!ok) {
        statusBar()->showMessage(QStringLiteral("Keyword update failed: %1").arg(error), 6000);
    }
    return ok;
}

void MainWindow::setLibraryFavoritesOnly(bool enabled) {
    if (!m_libraryFavoritesOnly) {
        return;
    }
    {
        const QSignalBlocker blocker(m_libraryFavoritesOnly);
        m_libraryFavoritesOnly->setChecked(enabled);
    }
    applyBinFilter();
}

bool MainWindow::libraryFavoritesOnly() const {
    return m_libraryFavoritesOnly && m_libraryFavoritesOnly->isChecked();
}

void MainWindow::setLibrarySearch(const QString &text) {
    if (m_binFilter) {
        m_binFilter->setText(text);
    }
    applyBinFilter();
}

void MainWindow::toggleFavoriteSelected() {
    const QStringList ids = selectedSourceIds();
    const QString current = selectedSourceId();
    if (ids.isEmpty()) {
        return;
    }
    // The clicked tile decides the direction; every other selected tile gets
    // the same favorite state in one transaction.
    const QString pivot = ids.contains(current) ? current : ids.first();
    const bool favorite = !sourceMetadata(pivot).value(QStringLiteral("favorite")).toBool();
    QString error;
    if (!setSourcesFavorite(ids, favorite, &error)) {
        statusBar()->showMessage(QStringLiteral("Favorite update failed: %1").arg(error), 6000);
        return;
    }
    if (ids.size() == 1) {
        statusBar()->showMessage(favorite ? QStringLiteral("Added %1 to Favorites").arg(ids.first())
                                          : QStringLiteral("Removed %1 from Favorites").arg(ids.first()),
                                 3000);
    } else {
        statusBar()->showMessage(favorite
                                     ? QStringLiteral("Added %1 clips to Favorites").arg(ids.size())
                                     : QStringLiteral("Removed %1 clips from Favorites").arg(ids.size()),
                                 3000);
    }
}

void MainWindow::editKeywordsSelected() {
    const QStringList ids = selectedSourceIds();
    if (ids.isEmpty()) {
        return;
    }
    const QString sourceId = ids.first();
    QStringList keywords;
    QString caption;
    if (ids.size() == 1) {
        const QJsonObject metadata = sourceMetadata(sourceId);
        const QJsonObject source = sourceById(sourceId);
        caption = source.value(QStringLiteral("caption")).toString();
        for (const QJsonValue &value : metadata.value(QStringLiteral("keywords")).toArray()) {
            keywords.append(value.toString());
        }
    } else {
        // Multi-edit starts from the keywords every selected clip already
        // shares, so applying replaces the whole list on each clip.
        for (const QString &id : ids) {
            QStringList own;
            for (const QJsonValue &value : sourceMetadata(id).value(QStringLiteral("keywords")).toArray()) {
                own.append(value.toString());
            }
            if (id == sourceId) {
                keywords = own;
            } else {
                QStringList shared;
                for (const QString &keyword : keywords) {
                    if (own.contains(keyword, Qt::CaseInsensitive)) {
                        shared.append(keyword);
                    }
                }
                keywords = shared;
            }
        }
    }
    KeywordsDialog dialog(ids.size() > 1 ? QStringLiteral("%1 clips").arg(ids.size())
                                         : (caption.isEmpty() ? sourceId : caption),
                          keywords, this);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    QString error;
    const bool ok = ids.size() > 1
        ? setSourcesKeywords(ids, dialog.keywords(), &error)
        : applySourceMetadata(sourceId, sourceMetadata(sourceId).value(QStringLiteral("favorite")).toBool(),
                              dialog.keywords(), &error);
    if (!ok) {
        if (!m_smokeMode) {
            QMessageBox::warning(this, QStringLiteral("Edit Keywords"),
                                 QStringLiteral("Keywords were not updated: %1").arg(error));
        } else {
            statusBar()->showMessage(QStringLiteral("Keyword update failed: %1").arg(error), 6000);
        }
        return;
    }
    statusBar()->showMessage(ids.size() > 1
                                 ? QStringLiteral("Keywords updated for %1 clips").arg(ids.size())
                                 : QStringLiteral("Keywords updated for %1").arg(sourceId),
                             3000);
}

void MainWindow::togglePlayback() {
    if (isPlaying()) {
        stopPlayback();
        return;
    }
    // Space plays the front viewer: Source plays the selected Library clip,
    // Project plays the timeline.
    if (m_sourceViewerShown) {
        startSourcePlayback();
        return;
    }
    const int duration = m_status.value(QStringLiteral("duration_frames")).toInt();
    if (duration <= 0) {
        return;
    }
    // Playback always plays the timeline, so bring the Project view forward.
    setViewerMode(false);
    if (m_preview) {
        m_preview->clearErrorBanner();
    }
    int loopStart = 0;
    int loopEnd = -1;
    const bool loop = playbackLoopRange(&loopStart, &loopEnd);
    const int limit = loop ? loopEnd + 1 : duration;
    if (m_playhead >= limit || (loop && m_playhead < loopStart)) {
        const int start = loop ? loopStart : 0;
        m_timeline->setPlayhead(start);
        onPlayheadChanged(start);
    }
    if (m_player.isAvailable()) {
        startRealPlayback();
        return;
    }
    // No ffplay on this machine: fall back to the stepped timer so playback
    // stays possible everywhere. Stepped playback is silent, so no meter feed.
    clearMeter();
    if (m_actPlay) {
        m_actPlay->setText(QStringLiteral("&Pause (stepped)"));
    }
    updatePlaybackControls();
    m_playTimer.start();
}

void MainWindow::toggleSourcePlayback() {
    if (m_sourcePlaying) {
        stopPlayback();
        return;
    }
    startSourcePlayback();
}

void MainWindow::startSourcePlayback() {
    const QListWidgetItem *item = m_bin ? m_bin->currentItem() : nullptr;
    const QString sourceId = item ? item->data(Library::RoleSourceId).toString() : QString();
    const int length = item ? qMax(0, item->data(Library::RoleLength).toInt()) : 0;
    if (sourceId.isEmpty() || length <= 0) {
        statusBar()->showMessage(
            QStringLiteral("Select a Library clip to play in the Source viewer"), 3000);
        return;
    }
    setViewerMode(true);
    m_sourcePreview->clearErrorBanner();
    SourceRange &range = m_sourceRanges[sourceId];
    range.frame = qBound(0, range.frame, length - 1);
    const int startFrame = range.in >= 0 ? qBound(0, range.in, length - 1) : range.frame;
    const int endFrame = range.out >= 0 ? qBound(startFrame, range.out, length - 1) : length - 1;
    if (range.frame >= endFrame) {
        range.frame = startFrame;
    }
    m_sourcePlayId = sourceId;
    m_sourcePlayStartFrame = startFrame;
    m_sourcePlayEndFrame = endFrame;
    m_sourcePlayLength = length;
    m_sourcePlayFps = qMax(1.0, projectFps());
    m_sourcePlaying = true;
    m_sourcePlayClock.restart();
    QString resource = sourceById(sourceId).value(QStringLiteral("resource")).toString();
    if (!resource.isEmpty() && QFileInfo(resource).isRelative()) {
        resource = QDir(m_session.sessionDir()).filePath(resource);
    }
    const Library::Kind kind = static_cast<Library::Kind>(item->data(Library::RoleKind).toInt());
    bool started = false;
    if (kind == Library::Video && !resource.isEmpty() && QFileInfo::exists(resource)
        && m_sourcePlayer.isAvailable()) {
        QRect geometry;
        if (m_sourcePreview && m_sourcePreview->isVisible()) {
            geometry = QRect(m_sourcePreview->mapToGlobal(QPoint(0, 0)), m_sourcePreview->size());
        }
        QString error;
        const double startSeconds = startFrame / m_sourcePlayFps;
        const double durationSeconds = (endFrame - startFrame + 1) / m_sourcePlayFps;
        started = m_sourcePlayer.start(resource, geometry, &error, startSeconds, durationSeconds);
        if (!started) {
            statusBar()->showMessage(
                QStringLiteral("Source player unavailable, stepping frames: %1").arg(error), 4000);
        }
    }
    m_sourcePlayTimer.start();
    updatePlaybackControls();
    statusBar()->showMessage(
        started ? QStringLiteral("Playing source %1 frames %2-%3").arg(sourceId).arg(startFrame).arg(endFrame)
                : QStringLiteral("Stepping source %1 frames %2-%3").arg(sourceId).arg(startFrame).arg(endFrame),
        2500);
}

void MainWindow::onSourcePlaybackTick() {
    if (!m_sourcePlaying) {
        return;
    }
    const int total = m_sourcePlayEndFrame - m_sourcePlayStartFrame + 1;
    if (total <= 0) {
        stopSourcePlayback();
        return;
    }
    const int elapsed = static_cast<int>(m_sourcePlayClock.elapsed() * m_sourcePlayFps / 1000.0);
    const int frame = qBound(0, m_sourcePlayStartFrame + qMax(0, elapsed), m_sourcePlayLength - 1);
    if (m_sourcePlayer.isRunning()) {
        // ffplay (or the dry-run stand-in) drives the picture; advance the
        // remembered source frame and stop when the range finishes.
        m_sourceRanges[m_sourcePlayId].frame = frame;
        if (elapsed >= total) {
            stopSourcePlayback();
        }
        return;
    }
    if (m_sourceRanges[m_sourcePlayId].frame != frame) {
        m_sourceRanges[m_sourcePlayId].frame = frame;
        refreshSourceViewer();
    }
    if (elapsed >= total - 1) {
        stopSourcePlayback();
    }
}

void MainWindow::stopSourcePlayback() {
    if (!m_sourcePlaying) {
        return;
    }
    m_sourcePlaying = false;
    m_sourcePlayTimer.stop();
    m_sourcePlayer.stop();
    updatePlaybackControls();
    if (m_sourceViewerShown) {
        refreshSourceViewer();
    }
}

void MainWindow::updatePlaybackControls() {
    const bool playing = isPlaying();
    if (m_btnPlay) {
        Icons::setButtonIcon(m_btnPlay, playing ? QStringLiteral("pause") : QStringLiteral("play"), 18, false);
        const QString tip = playing
            ? QStringLiteral("Pause playback (Space)")
            : (m_sourceViewerShown ? QStringLiteral("Play the selected Library clip (Space)")
                                   : QStringLiteral("Play the timeline (Space)"));
        m_btnPlay->setToolTip(tip);
        m_btnPlay->setAccessibleName(playing ? QStringLiteral("Pause") : QStringLiteral("Play"));
        m_btnPlay->setAccessibleDescription(tip);
    }
    if (m_actPlay) {
        if (!playing) {
            m_actPlay->setText(QStringLiteral("&Play / Pause"));
        } else if (m_playTimer.isActive() || (m_sourcePlaying && !m_sourcePlayer.isRunning())) {
            m_actPlay->setText(QStringLiteral("&Pause (stepped)"));
        } else {
            m_actPlay->setText(QStringLiteral("&Pause"));
        }
    }
}

void MainWindow::applyPreviewAudioSettings() {
    const int volume = m_volumeSlider ? m_volumeSlider->value() : 100;
    const bool muted = m_btnMute && m_btnMute->isChecked();
    m_player.setVolume(volume);
    m_player.setMuted(muted);
    m_sourcePlayer.setVolume(volume);
    m_sourcePlayer.setMuted(muted);
    if (m_btnMute) {
        Icons::setButtonIcon(m_btnMute, muted ? QStringLiteral("volume-x") : QStringLiteral("volume-2"), 16, false);
        const QString tip = muted ? QStringLiteral("Preview audio muted; click to unmute")
                                  : QStringLiteral("Mute preview audio");
        m_btnMute->setToolTip(tip);
        m_btnMute->setAccessibleName(tip);
        m_btnMute->setAccessibleDescription(tip);
    }
    if (m_volumeSlider) {
        m_volumeSlider->setToolTip(QStringLiteral("Preview volume %1%, saved between launches").arg(volume));
    }
}

void MainWindow::setPreviewVolume(int volume) {
    volume = qBound(0, volume, 100);
    if (m_volumeSlider) {
        const QSignalBlocker blocker(m_volumeSlider);
        m_volumeSlider->setValue(volume);
    }
    QSettings().setValue(QStringLiteral("playback/volume"), volume);
    applyPreviewAudioSettings();
}

int MainWindow::previewVolume() const {
    return m_volumeSlider ? m_volumeSlider->value() : m_player.volume();
}

void MainWindow::setPreviewMuted(bool muted) {
    if (m_btnMute) {
        const QSignalBlocker blocker(m_btnMute);
        m_btnMute->setChecked(muted);
    }
    QSettings().setValue(QStringLiteral("playback/muted"), muted);
    applyPreviewAudioSettings();
}

bool MainWindow::previewMuted() const {
    return m_btnMute && m_btnMute->isChecked();
}

void MainWindow::setLoopZoneEnabled(bool enabled) {
    if (m_actLoopZone) {
        const QSignalBlocker blocker(m_actLoopZone);
        m_actLoopZone->setChecked(enabled);
    }
}

bool MainWindow::loopZoneEnabled() const {
    return m_actLoopZone && m_actLoopZone->isChecked();
}

PreviewWidget *MainWindow::activeViewer() const {
    if (m_sourceViewerShown) {
        return m_sourcePreview;
    }
    return m_preview;
}

void MainWindow::setViewerZoom(int mode) {
    PreviewWidget *viewer = activeViewer();
    if (!viewer) {
        return;
    }
    switch (mode) {
    case 1:
        viewer->setZoomMode(PreviewWidget::ZoomActual);
        break;
    case 2:
        viewer->setZoomMode(PreviewWidget::ZoomDouble);
        break;
    default:
        viewer->setZoomMode(PreviewWidget::ZoomFit);
        break;
    }
    updateViewerZoomLabel();
}

int MainWindow::viewerZoom() const {
    const PreviewWidget *viewer = activeViewer();
    return viewer ? static_cast<int>(viewer->zoomMode()) : 0;
}

void MainWindow::updateViewerZoomLabel() {
    PreviewWidget *viewer = activeViewer();
    if (m_viewerZoomLabel) {
        m_viewerZoomLabel->setText(viewer ? viewer->zoomLabel() : QStringLiteral("Fit"));
    }
    const int mode = viewer ? static_cast<int>(viewer->zoomMode()) : 0;
    QAction *zoomActions[3] = {m_actZoomFit, m_actZoom100, m_actZoom200};
    for (int i = 0; i < 3; ++i) {
        if (zoomActions[i]) {
            const QSignalBlocker blocker(zoomActions[i]);
            zoomActions[i]->setChecked(i == mode);
        }
    }
}

bool MainWindow::playbackLoopRange(int *start, int *endFrame) const {
    if (!loopZoneEnabled()) {
        return false;
    }
    const QJsonValue zoneValue = m_status.value(QStringLiteral("zone"));
    if (!zoneValue.isObject()) {
        return false;
    }
    const QJsonObject zone = zoneValue.toObject();
    const int zoneDuration = zone.value(QStringLiteral("duration")).toInt(0);
    const int duration = m_status.value(QStringLiteral("duration_frames")).toInt();
    if (zoneDuration <= 0 || duration <= 0) {
        return false;
    }
    const int zoneStart = qBound(0, zone.value(QStringLiteral("start")).toInt(0), duration - 1);
    const int zoneEnd = qMin(duration, zoneStart + zoneDuration) - 1;
    if (zoneEnd < zoneStart) {
        return false;
    }
    if (start) {
        *start = zoneStart;
    }
    if (endFrame) {
        *endFrame = zoneEnd;
    }
    return true;
}

int MainWindow::playbackEndFrame() const {
    int loopStart = 0;
    int loopEnd = -1;
    if (playbackLoopRange(&loopStart, &loopEnd)) {
        return loopEnd + 1;
    }
    return m_status.value(QStringLiteral("duration_frames")).toInt();
}

void MainWindow::showPlaybackErrorBanner(const QString &message) {
    stopPlayback();
    if (m_preview) {
        m_preview->setErrorBanner(message.isEmpty() ? QStringLiteral("Preview failed")
                                                    : QStringLiteral("Preview failed: %1").arg(message));
    }
    statusBar()->showMessage(QStringLiteral("Playback stopped: %1").arg(message), 8000);
}

void MainWindow::retryPlayback() {
    if (m_preview) {
        m_preview->clearErrorBanner();
    }
    if (isPlaying()) {
        stopPlayback();
    }
    setViewerMode(false);
    togglePlayback();
}

void MainWindow::startRealPlayback() {
    m_realPlaying = true;
    if (m_preview) {
        m_preview->clearErrorBanner();
        m_preview->setBuffering(true);
    }
    updatePlaybackControls();
    if (m_smokeMode || m_player.isDryRun()) {
        // Scripted smoke tests (and tooling driving the dry-run player) expect
        // the chunk to be rendered and handed to the player synchronously.
        m_playbackTimer.start();
        requestPlaybackChunk(m_playhead);
        return;
    }
    // Normal playback never blocks the UI thread: render the first chunk on a
    // worker thread and keep editing/scrubbing responsive while it runs.
    ++m_playGeneration;
    m_chunkActive = false;
    m_readyChunkValid = false;
    m_readyChunk = PlayChunk();
    m_chunkInFlight = false;
    m_chunkInFlightStart = -1;
    m_waitingForChunk = true;
    m_waitingChunkStart = m_playhead;
    m_playbackTimer.start();
    requestPlaybackChunkAsync(m_playhead, true);
}

void MainWindow::requestPlaybackChunkAsync(int startFrame, bool waitForIt) {
    if (!m_realPlaying || m_chunkInFlight) {
        return;
    }
    const int limit = playbackEndFrame();
    const int frames = qMin(m_playChunkFrames, limit - startFrame);
    if (frames <= 0) {
        stopPlayback();
        return;
    }
    const QJsonObject profile = m_status.value(QStringLiteral("profile")).toObject();
    const int profileWidth = qMax(2, profile.value(QStringLiteral("width")).toInt(1920));
    const int width = qBound(160, profileWidth, 640);
    m_chunkInFlight = true;
    m_chunkInFlightStart = startFrame;
    const int generation = m_playGeneration;
    if (waitForIt) {
        statusBar()->showMessage(
            QStringLiteral("Buffering preview from frame %1...").arg(startFrame), 10000);
    }
    AsyncRpc::call(
        m_session.sessionDir(), QStringLiteral("preview.playback"),
        QJsonObject{{QStringLiteral("start"), startFrame},
                    {QStringLiteral("frames"), frames},
                    {QStringLiteral("width"), width},
                    {QStringLiteral("audio"), true},
                    {QStringLiteral("proxies"), m_useProxies}},
        this, [this, generation, startFrame](const RpcReply &reply) {
            onPlaybackChunkReady(generation, startFrame, reply);
        });
}

void MainWindow::onPlaybackChunkReady(int generation, int startFrame, const RpcReply &reply) {
    if (generation != m_playGeneration || !m_realPlaying) {
        return; // stale result from a previous playback run
    }
    m_chunkInFlight = false;
    m_chunkInFlightStart = -1;
    if (!reply.ok) {
        if (m_waitingForChunk) {
            // Playback preview failed (no melt, broken media...): keep editing
            // responsive by falling back to stepped playback.
            fallbackToSteppedPlayback(reply.error);
        } else {
            // A chunk failed while playback was rolling: stop at the current
            // frame and offer an inline Retry instead of failing silently.
            showPlaybackErrorBanner(reply.error);
        }
        return;
    }
    const QJsonObject clip = reply.result.toObject();
    PlayChunk chunk;
    chunk.start = startFrame;
    chunk.frames = clip.value(QStringLiteral("frames")).toInt();
    chunk.end = startFrame + chunk.frames - 1;
    chunk.file = clip.value(QStringLiteral("output")).toString();
    chunk.usedProxies = clip.value(QStringLiteral("used_proxies")).toBool();
    chunk.durationMs = clip.value(QStringLiteral("duration_ms")).toDouble(0.0);
    if (chunk.durationMs <= 0.0) {
        chunk.durationMs = qMax(1, chunk.frames) * 1000.0 / qMax(1.0, projectFps());
    }
    chunk.audioLevels = clip.value(QStringLiteral("audio_levels")).toObject();
    if (m_chunkActive) {
        // Prefetched chunk for the gap right after the one now playing.
        if (startFrame == m_playChunkEnd + 1) {
            m_readyChunk = chunk;
            m_readyChunkValid = true;
        }
        return;
    }
    if (m_waitingForChunk) {
        if (startFrame == m_waitingChunkStart) {
            beginChunkPlayback(chunk);
        } else {
            // A stale chunk arrived while waiting for another start frame.
            requestPlaybackChunkAsync(m_waitingChunkStart, true);
        }
    }
}

void MainWindow::beginChunkPlayback(const PlayChunk &chunk) {
    if (m_preview) {
        m_preview->setBuffering(false);
        m_preview->clearErrorBanner();
    }
    m_waitingForChunk = false;
    m_waitingChunkStart = -1;
    m_readyChunkValid = false;
    m_readyChunk = PlayChunk();
    m_playChunkStart = chunk.start;
    m_playChunkEnd = chunk.end;
    m_playClock.restart();
    m_playChunkDurationMs = chunk.durationMs;
    loadMeterLevels(chunk.audioLevels);
    QRect geometry;
    if (m_preview && m_preview->isVisible()) {
        geometry = QRect(m_preview->mapToGlobal(QPoint(0, 0)), m_preview->size());
    }
    QString error;
    if (!m_player.start(chunk.file, geometry, &error)) {
        fallbackToSteppedPlayback(QStringLiteral("Player could not start: %1").arg(error));
        return;
    }
    m_chunkActive = true;
    applyMeterAt(0.0);
    statusBar()->showMessage(
        chunk.usedProxies
            ? QStringLiteral("Playing frames %1-%2 (proxy preview)")
                  .arg(m_playChunkStart)
                  .arg(m_playChunkEnd)
            : QStringLiteral("Playing frames %1-%2").arg(m_playChunkStart).arg(m_playChunkEnd),
        2500);
    maybePrefetchNextChunk();
}

void MainWindow::maybePrefetchNextChunk() {
    if (!m_realPlaying || !m_chunkActive || m_chunkInFlight || m_readyChunkValid) {
        return;
    }
    const int next = m_playChunkEnd + 1;
    const int limit = playbackEndFrame();
    if (next >= limit) {
        return;
    }
    requestPlaybackChunkAsync(next, false);
}

void MainWindow::fallbackToSteppedPlayback(const QString &error) {
    statusBar()->showMessage(
        QStringLiteral("Real-time preview unavailable: %1").arg(error), 6000);
    ++m_playGeneration;
    m_realPlaying = false;
    m_chunkActive = false;
    m_waitingForChunk = false;
    m_waitingChunkStart = -1;
    m_chunkInFlight = false;
    m_chunkInFlightStart = -1;
    m_readyChunkValid = false;
    m_readyChunk = PlayChunk();
    m_playbackTimer.stop();
    clearMeter();
    if (m_preview) {
        m_preview->setBuffering(false);
    }
    updatePlaybackControls();
    m_playTimer.start();
}

void MainWindow::requestPlaybackChunk(int startFrame) {
    // Synchronous render used by the smoke test / dry-run player.
    const int limit = playbackEndFrame();
    const int frames = qMin(m_playChunkFrames, limit - startFrame);
    if (!m_realPlaying || frames <= 0) {
        stopPlayback();
        return;
    }
    const QJsonObject profile = m_status.value(QStringLiteral("profile")).toObject();
    const int profileWidth = qMax(2, profile.value(QStringLiteral("width")).toInt(1920));
    const int width = qBound(160, profileWidth, 640);
    QRect geometry;
    if (m_preview && m_preview->isVisible()) {
        geometry = QRect(m_preview->mapToGlobal(QPoint(0, 0)), m_preview->size());
    }
    QApplication::setOverrideCursor(Qt::WaitCursor);
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("preview.playback"),
        QJsonObject{{QStringLiteral("start"), startFrame},
                    {QStringLiteral("frames"), frames},
                    {QStringLiteral("width"), width},
                    {QStringLiteral("audio"), true},
                    {QStringLiteral("proxies"), m_useProxies}});
    QApplication::restoreOverrideCursor();
    if (!reply.ok) {
        fallbackToSteppedPlayback(reply.error);
        return;
    }
    const QJsonObject clip = reply.result.toObject();
    PlayChunk chunk;
    chunk.start = startFrame;
    chunk.frames = clip.value(QStringLiteral("frames")).toInt();
    chunk.end = startFrame + chunk.frames - 1;
    chunk.file = clip.value(QStringLiteral("output")).toString();
    chunk.usedProxies = clip.value(QStringLiteral("used_proxies")).toBool();
    chunk.durationMs = clip.value(QStringLiteral("duration_ms")).toDouble(0.0);
    if (chunk.durationMs <= 0.0) {
        chunk.durationMs = qMax(1, chunk.frames) * 1000.0 / qMax(1.0, projectFps());
    }
    chunk.audioLevels = clip.value(QStringLiteral("audio_levels")).toObject();
    m_playChunkStart = chunk.start;
    m_playChunkEnd = chunk.end;
    m_playClock.restart();
    m_playChunkDurationMs = chunk.durationMs;
    loadMeterLevels(chunk.audioLevels);
    QString error;
    if (!m_player.start(chunk.file, geometry, &error)) {
        fallbackToSteppedPlayback(QStringLiteral("Player could not start: %1").arg(error));
        return;
    }
    m_chunkActive = true;
    m_waitingForChunk = false;
    m_waitingChunkStart = -1;
    if (m_preview) {
        m_preview->setBuffering(false);
        m_preview->clearErrorBanner();
    }
    applyMeterAt(0.0);
    statusBar()->showMessage(
        chunk.usedProxies
            ? QStringLiteral("Playing frames %1-%2 (proxy preview)")
                  .arg(m_playChunkStart)
                  .arg(m_playChunkEnd)
            : QStringLiteral("Playing frames %1-%2").arg(m_playChunkStart).arg(m_playChunkEnd),
        2500);
}

void MainWindow::onPlaybackTick() {
    if (!m_realPlaying) {
        return;
    }
    if (!m_chunkActive) {
        // Still waiting for the first/next chunk to render in the background.
        return;
    }
    const int limit = playbackEndFrame();
    const double fps = qMax(1.0, projectFps());
    const qint64 elapsedMs = m_playClock.elapsed();
    const int elapsedFrame = m_playChunkStart + static_cast<int>(elapsedMs * fps / 1000.0);
    if (elapsedFrame <= m_playChunkEnd) {
        // Meter follows the rendered chunk in real time using its own audio
        // peak/RMS buckets. It resets when the next chunk is requested.
        applyMeterAt(static_cast<double>(elapsedMs));
        if (elapsedFrame != m_playhead) {
            m_timeline->setPlayhead(elapsedFrame);
            m_playhead = elapsedFrame;
            updateStatusBar();
        }
        return;
    }
    // Chunk finished: roll on to the next chunk or stop at the project end.
    const int next = m_playChunkEnd + 1;
    if (next < limit) {
        if (m_smokeMode || m_player.isDryRun()) {
            requestPlaybackChunk(next);
            return;
        }
        m_chunkActive = false;
        m_timeline->setPlayhead(next);
        m_playhead = next;
        updateStatusBar();
        if (m_readyChunkValid && m_readyChunk.start == next) {
            const PlayChunk ready = m_readyChunk;
            m_readyChunkValid = false;
            m_readyChunk = PlayChunk();
            beginChunkPlayback(ready);
            return;
        }
        m_readyChunkValid = false;
        m_readyChunk = PlayChunk();
        m_waitingForChunk = true;
        m_waitingChunkStart = next;
        if (m_preview) {
            m_preview->setBuffering(true);
        }
        if (!m_chunkInFlight) {
            requestPlaybackChunkAsync(next, true);
        } else {
            statusBar()->showMessage(
                QStringLiteral("Buffering preview from frame %1...").arg(next), 10000);
        }
        return;
    }
    // Loop Zone: wrap back to the zone start and keep playing.
    int loopStart = 0;
    int loopEnd = -1;
    if (playbackLoopRange(&loopStart, &loopEnd)) {
        m_chunkActive = false;
        m_readyChunkValid = false;
        m_readyChunk = PlayChunk();
        m_timeline->setPlayhead(loopStart);
        m_playhead = loopStart;
        updateStatusBar();
        if (m_smokeMode || m_player.isDryRun()) {
            requestPlaybackChunk(loopStart);
            return;
        }
        m_waitingForChunk = true;
        m_waitingChunkStart = loopStart;
        if (m_preview) {
            m_preview->setBuffering(true);
        }
        requestPlaybackChunkAsync(loopStart, true);
        return;
    }
    const int endFrame = qMin(m_playChunkEnd + 1, limit);
    m_timeline->setPlayhead(endFrame);
    m_playhead = endFrame;
    stopPlayback();
    updateStatusBar();
}

// ---------------------------------------------------------------------------
// Slice 8: proxies and the render queue

QJsonObject MainWindow::fetchProxies() {
    if (m_session.sessionDir().isEmpty()) {
        return QJsonObject();
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("media.proxies"));
    return reply.ok ? reply.result.toObject() : QJsonObject();
}

void MainWindow::updateLibraryProxyState() {
    m_proxyBySource.clear();
    m_proxyReady = 0;
    m_proxyStale = 0;
    m_proxyMissing = 0;
    const QJsonObject info = fetchProxies();
    if (info.isEmpty()) {
        return;
    }
    m_proxyReady = info.value(QStringLiteral("ready")).toInt();
    m_proxyStale = info.value(QStringLiteral("stale")).toInt();
    m_proxyMissing = info.value(QStringLiteral("missing")).toInt();
    for (const QJsonValue &value : info.value(QStringLiteral("sources")).toArray()) {
        const QJsonObject source = value.toObject();
        const QString id = source.value(QStringLiteral("source_id")).toString();
        if (source.value(QStringLiteral("proxy_stale")).toBool()) {
            m_proxyBySource.insert(id, QStringLiteral("stale"));
        } else if (source.value(QStringLiteral("proxy_ready")).toBool()) {
            m_proxyBySource.insert(id, QStringLiteral("proxied"));
        } else if (source.value(QStringLiteral("candidate")).toBool()) {
            m_proxyBySource.insert(id, QStringLiteral("candidate"));
        }
    }
    refreshProxyActionState();
}

void MainWindow::refreshProxyActionState() {
    if (!m_actProxies) {
        return;
    }
    m_actProxies->setEnabled(!m_session.sessionDir().isEmpty() && !m_readOnly);
    const int pending = m_proxyMissing + m_proxyStale;
    m_actProxies->setToolTip(
        pending > 0
            ? QStringLiteral("Build or refresh %1 editing proxy(ies) for bin media (originals are never modified)")
                  .arg(pending)
            : QStringLiteral("Editing proxies for preview; originals are never modified"));
}

QJsonObject MainWindow::buildProxyForSource(const QString &sourceId, QString *error, bool force) {
    if (m_session.sessionDir().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no session");
        }
        return QJsonObject();
    }
    QJsonObject params{{QStringLiteral("source_id"), sourceId}};
    if (force) {
        params.insert(QStringLiteral("force"), true);
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("media.proxy"), params);
    if (!reply.ok) {
        if (error) {
            *error = reply.error;
        }
        return QJsonObject();
    }
    return reply.result.toObject();
}

QJsonObject MainWindow::deleteProxyForSource(const QString &sourceId, QString *error) {
    if (m_session.sessionDir().isEmpty()) {
        if (error) {
            *error = QStringLiteral("no session");
        }
        return QJsonObject();
    }
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("media.proxy.delete"), QJsonObject{{QStringLiteral("source_id"), sourceId}});
    if (!reply.ok) {
        if (error) {
            *error = reply.error;
        }
        return QJsonObject();
    }
    return reply.result.toObject();
}

int MainWindow::generateProxies() {
    if (m_session.sessionDir().isEmpty() || m_readOnly) {
        return 0;
    }
    const QJsonObject info = fetchProxies();
    const QJsonArray sources = info.value(QStringLiteral("sources")).toArray();
    int built = 0;
    int failed = 0;
    QApplication::setOverrideCursor(Qt::WaitCursor);
    for (const QJsonValue &value : sources) {
        const QJsonObject source = value.toObject();
        // Stale proxies are rebuilt: only a fresh, ready proxy is skipped.
        if ((source.value(QStringLiteral("proxy_ready")).toBool()
             && !source.value(QStringLiteral("proxy_stale")).toBool())
            || !source.value(QStringLiteral("candidate")).toBool()
            || !source.value(QStringLiteral("exists")).toBool()) {
            continue;
        }
        const QString id = source.value(QStringLiteral("source_id")).toString();
        QString error;
        const QJsonObject result = buildProxyForSource(id, &error);
        if (result.isEmpty()) {
            ++failed;
        } else if (!result.value(QStringLiteral("reused")).toBool()) {
            ++built;
        }
    }
    QApplication::restoreOverrideCursor();
    refreshAll(false);
    statusBar()->showMessage(
        failed > 0 ? QStringLiteral("Built %1 proxy(ies); %2 failed").arg(built).arg(failed)
                   : QStringLiteral("Built %1 proxy(ies) for library media").arg(built),
        6000);
    return built;
}

void MainWindow::generateProxiesInteractive() {
    if (m_session.sessionDir().isEmpty() || m_readOnly) {
        return;
    }
    stopPlayback();
    generateProxies();
}

void MainWindow::toggleProxiesFromAction(bool enabled) {
    m_useProxies = enabled;
    QSettings settings;
    settings.setValue(QStringLiteral("playback/proxies"), enabled);
    settings.sync();
    if (isPlaying()) {
        stopPlayback();
    }
    statusBar()->showMessage(enabled ? QStringLiteral("Previews use proxies when available")
                                     : QStringLiteral("Previews use original media"),
                             3500);
}

QJsonObject MainWindow::enqueueRenderJob(const QJsonObject &params) {
    if (m_session.sessionDir().isEmpty()) {
        return QJsonObject();
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("render.enqueue"), params);
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("Could not queue render: %1").arg(reply.error), 8000);
        return QJsonObject();
    }
    const QJsonObject result = reply.result.toObject();
    refreshQueue();
    if (result.value(QStringLiteral("status")).toString() == QStringLiteral("queued")) {
        showInspectorTab(QStringLiteral("Render Queue"));
    }
    return result;
}

bool MainWindow::refreshQueue() {
    if (m_session.sessionDir().isEmpty()) {
        return false;
    }
    const RpcReply reply = m_session.rpc().call(QStringLiteral("render.queue"));
    if (!reply.ok) {
        return false;
    }
    m_queueState = reply.result.toObject();
    refreshQueueList();
    return true;
}

void MainWindow::refreshQueueList() {
    if (!m_queueList || !m_queueCounts) {
        return;
    }
    const QJsonArray jobs = m_queueState.value(QStringLiteral("jobs")).toArray();
    const QString selectedId = m_queueList->currentItem()
        ? m_queueList->currentItem()->data(Qt::UserRole).toString()
        : QString();
    {
        const QSignalBlocker blocker(m_queueList);
        m_queueList->clear();
        for (const QJsonValue &value : jobs) {
            const QJsonObject job = value.toObject();
            const QString id = job.value(QStringLiteral("id")).toString();
            const QString status = job.value(QStringLiteral("status")).toString();
            const QString format = job.value(QStringLiteral("format")).toString();
            const QString label = job.value(QStringLiteral("label")).toString();
            const QJsonValue revisionValue = job.value(QStringLiteral("revision"));
            // Queued jobs render the project revision captured at enqueue
            // (from an immutable snapshot); legacy records show as "rev n/a".
            const QString revisionText = revisionValue.isDouble()
                ? QStringLiteral("rev %1").arg(revisionValue.toInt())
                : QStringLiteral("rev n/a");
            const QJsonObject progress = job.value(QStringLiteral("progress")).toObject();
            const bool cancelling = job.value(QStringLiteral("cancel_requested")).toBool();
            QString statusText = status;
            if (status == QLatin1String("running") && !progress.isEmpty()) {
                statusText = QStringLiteral("running %1%").arg(
                    progress.value(QStringLiteral("percent")).toInt());
                if (cancelling) {
                    statusText += QStringLiteral(", cancelling");
                }
            }
            const QString text =
                QStringLiteral("%1  [%2]  %3  %4\n%5  (%6 + %7 fr)")
                    .arg(id, statusText, format == QLatin1String("png_sequence")
                                              ? QStringLiteral("PNG")
                                              : QStringLiteral("MP4"),
                         revisionText, label)
                    .arg(job.value(QStringLiteral("start")).toInt())
                    .arg(job.value(QStringLiteral("frames")).toInt());
            auto *item = new QListWidgetItem(text, m_queueList);
            item->setData(Qt::UserRole, id);
            item->setData(Qt::UserRole + 1, status);
            QString tip = job.value(QStringLiteral("out")).toString();
            if (revisionValue.isDouble()) {
                tip += QStringLiteral("\nrevision: %1").arg(revisionValue.toInt());
            } else {
                tip += QStringLiteral("\nrevision: not recorded (legacy queue record; refused when run)");
            }
            const QString snapshot = job.value(QStringLiteral("snapshot")).toString();
            if (!snapshot.isEmpty()) {
                tip += QStringLiteral("\nsnapshot: %1").arg(snapshot);
            }
            if (status == QLatin1String("running") && !progress.isEmpty()) {
                tip += QStringLiteral("\nprogress: %1% (%2/%3 frames)")
                           .arg(progress.value(QStringLiteral("percent")).toInt())
                           .arg(progress.value(QStringLiteral("frames_done")).toInt())
                           .arg(progress.value(QStringLiteral("frames_total")).toInt());
            }
            if (cancelling) {
                tip += QStringLiteral("\ncancel requested");
            }
            if (job.value(QStringLiteral("error")).isString()) {
                tip += QStringLiteral("\nerror: %1").arg(job.value(QStringLiteral("error")).toString());
            }
            item->setToolTip(tip);
            if (id == selectedId) {
                m_queueList->setCurrentItem(item);
            }
        }
    }
    const QJsonObject counts = m_queueState.value(QStringLiteral("counts")).toObject();
    const int total = counts.value(QStringLiteral("total")).toInt();
    if (total == 0) {
        m_queueCounts->setText(QStringLiteral("Queue empty"));
    } else {
        m_queueCounts->setText(
            QStringLiteral("%1 queued | %2 running | %3 done | %4 failed | %5 cancelled")
                .arg(counts.value(QStringLiteral("queued")).toInt())
                .arg(counts.value(QStringLiteral("running")).toInt())
                .arg(counts.value(QStringLiteral("completed")).toInt())
                .arg(counts.value(QStringLiteral("failed")).toInt())
                .arg(counts.value(QStringLiteral("cancelled")).toInt()));
    }
    if (m_queueEmpty) {
        m_queueEmpty->setVisible(total == 0);
    }
    const bool workerRunning = m_queueWorker && m_queueWorker->state() != QProcess::NotRunning;
    if (m_btnRunQueue) {
        m_btnRunQueue->setText(workerRunning ? QStringLiteral("Rendering...") : QStringLiteral("Run Queue"));
    }
    updateQueueButtons();
    updateWindowTitle();
    updateActions();
}

QJsonObject MainWindow::selectedQueueJob() const {
    if (!m_queueList || !m_queueList->currentItem()) {
        return QJsonObject();
    }
    const QString id = m_queueList->currentItem()->data(Qt::UserRole).toString();
    const QJsonArray jobs = m_queueState.value(QStringLiteral("jobs")).toArray();
    for (const QJsonValue &value : jobs) {
        const QJsonObject job = value.toObject();
        if (job.value(QStringLiteral("id")).toString() == id) {
            return job;
        }
    }
    return QJsonObject();
}

bool MainWindow::selectQueueJob(const QString &id) {
    if (!m_queueList || id.isEmpty()) {
        return false;
    }
    for (int row = 0; row < m_queueList->count(); ++row) {
        if (m_queueList->item(row)->data(Qt::UserRole).toString() == id) {
            m_queueList->setCurrentRow(row);
            return true;
        }
    }
    return false;
}

QString MainWindow::queueOutputFolder(const QJsonObject &job) const {
    const QString out = job.value(QStringLiteral("out")).toString();
    if (out.isEmpty()) {
        return QString();
    }
    return QFileInfo(out).absolutePath();
}

void MainWindow::updateQueueButtons() {
    const QListWidgetItem *item = m_queueList ? m_queueList->currentItem() : nullptr;
    const bool hasItem = item != nullptr;
    const QString status = hasItem ? item->data(Qt::UserRole + 1).toString() : QString();
    const QJsonObject job = selectedQueueJob();
    const QString out = job.value(QStringLiteral("out")).toString();
    const bool queued = hasItem && status == QLatin1String("queued");
    const bool workerRunning = m_queueWorker && m_queueWorker->state() != QProcess::NotRunning;
    const bool canEdit = queued && !workerRunning && !m_readOnly;
    if (m_btnOpenQueue) {
        m_btnOpenQueue->setEnabled(hasItem && status == QLatin1String("completed") && !out.isEmpty());
    }
    if (m_btnRevealQueue) {
        m_btnRevealQueue->setEnabled(hasItem && !out.isEmpty());
    }
    if (m_btnCopyQueue) {
        m_btnCopyQueue->setEnabled(hasItem && !out.isEmpty());
    }
    if (m_btnEditQueue) {
        m_btnEditQueue->setEnabled(canEdit);
    }
    if (m_btnDuplicateQueue) {
        m_btnDuplicateQueue->setEnabled(canEdit);
    }
    const int row = m_queueList && hasItem ? m_queueList->currentRow() : -1;
    const QJsonArray jobs = m_queueState.value(QStringLiteral("jobs")).toArray();
    bool queuedBefore = false;
    bool queuedAfter = false;
    for (int i = 0; i < jobs.size(); ++i) {
        if (jobs.at(i).toObject().value(QStringLiteral("status")).toString() != QLatin1String("queued")) {
            continue;
        }
        if (i < row) {
            queuedBefore = true;
        }
        if (i > row) {
            queuedAfter = true;
        }
    }
    if (m_btnQueueUp) {
        m_btnQueueUp->setEnabled(canEdit && queuedBefore);
    }
    if (m_btnQueueDown) {
        m_btnQueueDown->setEnabled(canEdit && queuedAfter);
    }
}

void MainWindow::openSelectedQueueOutput() {
    const QJsonObject job = selectedQueueJob();
    if (job.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a queue job first"), 4000);
        return;
    }
    const QString out = job.value(QStringLiteral("out")).toString();
    if (out.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("The selected job has no output path"), 4000);
        return;
    }
    const bool sequence = job.value(QStringLiteral("format")).toString() == QLatin1String("png_sequence");
    if (sequence) {
        const QString folder = queueOutputFolder(job);
        if (!QDir(folder).exists()) {
            statusBar()->showMessage(
                QStringLiteral("Output folder not found: %1").arg(QDir::toNativeSeparators(folder)), 5000);
            return;
        }
        if (m_smokeMode) {
            statusBar()->showMessage(
                QStringLiteral("Open Output: %1").arg(QDir::toNativeSeparators(folder)), 3000);
        } else {
            QDesktopServices::openUrl(QUrl::fromLocalFile(folder));
        }
        return;
    }
    if (!QFileInfo::exists(out)) {
        const QString status = job.value(QStringLiteral("status")).toString();
        statusBar()->showMessage(
            status == QLatin1String("completed")
                ? QStringLiteral("Output file is missing: %1").arg(QDir::toNativeSeparators(out))
                : QStringLiteral("Output is not ready yet (%1 is %2)")
                      .arg(job.value(QStringLiteral("id")).toString(), status),
            5000);
        return;
    }
    if (m_smokeMode) {
        statusBar()->showMessage(
            QStringLiteral("Open Output: %1").arg(QDir::toNativeSeparators(out)), 3000);
    } else {
        QDesktopServices::openUrl(QUrl::fromLocalFile(out));
    }
}

void MainWindow::revealSelectedQueueOutput() {
    const QJsonObject job = selectedQueueJob();
    if (job.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a queue job first"), 4000);
        return;
    }
    const QString out = job.value(QStringLiteral("out")).toString();
    if (out.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("The selected job has no output path"), 4000);
        return;
    }
    const bool sequence = job.value(QStringLiteral("format")).toString() == QLatin1String("png_sequence");
    const QString target = sequence ? queueOutputFolder(job) : QFileInfo(out).absoluteFilePath();
    if (!QFileInfo::exists(target)) {
        statusBar()->showMessage(
            QStringLiteral("Output not found: %1").arg(QDir::toNativeSeparators(target)), 5000);
        return;
    }
    if (m_smokeMode) {
        statusBar()->showMessage(
            QStringLiteral("Reveal Output: %1").arg(QDir::toNativeSeparators(target)), 3000);
        return;
    }
    if (sequence) {
        QDesktopServices::openUrl(QUrl::fromLocalFile(target));
    } else {
        QProcess::startDetached(QStringLiteral("explorer.exe"),
                                {QStringLiteral("/select,"), QDir::toNativeSeparators(target)});
    }
}

void MainWindow::copySelectedQueueOutputPath() {
    const QJsonObject job = selectedQueueJob();
    if (job.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("Select a queue job first"), 4000);
        return;
    }
    const QString out = job.value(QStringLiteral("out")).toString();
    if (out.isEmpty()) {
        statusBar()->showMessage(QStringLiteral("The selected job has no output path"), 4000);
        return;
    }
    if (QApplication::clipboard()) {
        QApplication::clipboard()->setText(out);
    }
    statusBar()->showMessage(
        QStringLiteral("Copied output path: %1").arg(QDir::toNativeSeparators(out)), 4000);
}

void MainWindow::duplicateSelectedQueueJob() {
    const QJsonObject job = selectedQueueJob();
    if (job.isEmpty() || job.value(QStringLiteral("status")).toString() != QLatin1String("queued")) {
        statusBar()->showMessage(QStringLiteral("Select a queued job to duplicate"), 4000);
        return;
    }
    const QString id = job.value(QStringLiteral("id")).toString();
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("render.duplicate"), QJsonObject{{QStringLiteral("id"), id}});
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("Duplicate failed: %1").arg(reply.error), 6000);
        refreshQueue();
        return;
    }
    const QJsonObject result = reply.result.toObject();
    const QString newId = result.value(QStringLiteral("job")).toObject()
                              .value(QStringLiteral("id")).toString();
    refreshQueue();
    selectQueueJob(newId);
    statusBar()->showMessage(QStringLiteral("Duplicated %1 as %2").arg(id, newId), 4000);
}

void MainWindow::moveSelectedQueueJob(int delta) {
    const QJsonObject job = selectedQueueJob();
    if (job.isEmpty() || job.value(QStringLiteral("status")).toString() != QLatin1String("queued")) {
        statusBar()->showMessage(QStringLiteral("Only queued jobs can be reordered"), 4000);
        return;
    }
    const int row = m_queueList ? m_queueList->currentRow() : -1;
    const int target = row + delta;
    if (row < 0 || target < 0) {
        return;
    }
    const QString id = job.value(QStringLiteral("id")).toString();
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("render.move"),
        QJsonObject{{QStringLiteral("id"), id}, {QStringLiteral("to_index"), target}});
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("Reorder failed: %1").arg(reply.error), 6000);
        refreshQueue();
        return;
    }
    refreshQueue();
    selectQueueJob(id);
    statusBar()->showMessage(QStringLiteral("Moved %1 to position %2").arg(id).arg(target + 1), 4000);
}

void MainWindow::editSelectedQueueJob() {
    const QJsonObject job = selectedQueueJob();
    if (job.isEmpty() || job.value(QStringLiteral("status")).toString() != QLatin1String("queued")) {
        statusBar()->showMessage(QStringLiteral("Select a queued job to edit"), 4000);
        return;
    }
    if (m_readOnly || m_session.sessionDir().isEmpty()) {
        return;
    }
    const QString id = job.value(QStringLiteral("id")).toString();
    const int duration = qMax(1, m_status.value(QStringLiteral("duration_frames")).toInt());
    const QJsonValue zoneValue = m_status.value(QStringLiteral("zone"));
    const QJsonObject zone = zoneValue.isObject() ? zoneValue.toObject() : QJsonObject();
    const bool hasZone = zone.contains(QStringLiteral("start"))
        && zone.value(QStringLiteral("duration")).toInt() > 0;
    QJsonArray presets;
    const RpcReply presetsReply = m_session.rpc().call(QStringLiteral("render.presets"));
    if (presetsReply.ok) {
        presets = presetsReply.result.toObject().value(QStringLiteral("presets")).toArray();
    }
    QJsonObject params = job.value(QStringLiteral("params")).toObject();
    if (!params.contains(QStringLiteral("out"))) {
        params.insert(QStringLiteral("out"), job.value(QStringLiteral("out")).toString());
        params.insert(QStringLiteral("start"), job.value(QStringLiteral("start")).toInt());
        params.insert(QStringLiteral("frames"), job.value(QStringLiteral("frames")).toInt());
        if (job.value(QStringLiteral("preset_id")).isString()) {
            params.insert(QStringLiteral("preset_id"), job.value(QStringLiteral("preset_id")).toString());
        }
    }
    RenderDialog dialog(QString(), duration, hasZone, zone.value(QStringLiteral("start")).toInt(),
                        zone.value(QStringLiteral("duration")).toInt(), m_playhead, this, presets,
                        params);
    dialog.setEditMode(true);
    configureRenderDialog(dialog);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    QJsonObject update = dialog.params();
    update.insert(QStringLiteral("id"), id);
    const QJsonObject result = renderWith(QStringLiteral("render.update"), update);
    if (result.value(QStringLiteral("status")).toString() == QLatin1String("queued")) {
        rememberRenderParams(update);
        refreshQueue();
        selectQueueJob(id);
    }
}

void MainWindow::cancelSelectedQueueJob() {
    const QListWidgetItem *item = m_queueList ? m_queueList->currentItem() : nullptr;
    if (!item) {
        statusBar()->showMessage(QStringLiteral("Select a queued job first"), 4000);
        return;
    }
    const QString id = item->data(Qt::UserRole).toString();
    const RpcReply reply = m_session.rpc().call(
        QStringLiteral("render.cancel"), QJsonObject{{QStringLiteral("id"), id}});
    if (!reply.ok) {
        statusBar()->showMessage(QStringLiteral("Cancel failed: %1").arg(reply.error), 6000);
        refreshQueue();
        return;
    }
    const QJsonObject result = reply.result.toObject();
    refreshQueue();
    if (result.value(QStringLiteral("status")).toString() == QStringLiteral("cancelling")) {
        statusBar()->showMessage(QStringLiteral("Cancel requested for %1").arg(id), 4000);
    } else {
        statusBar()->showMessage(QStringLiteral("Cancelled %1").arg(id), 4000);
    }
}

void MainWindow::runQueueInteractive() {
    if (m_session.sessionDir().isEmpty() || m_readOnly) {
        return;
    }
    if (m_queueWorker->state() != QProcess::NotRunning) {
        statusBar()->showMessage(QStringLiteral("Render queue is already running"), 3000);
        return;
    }
    stopPlayback();
    refreshQueue();
    m_queueRunIds.clear();
    for (const QJsonValue &value : m_queueState.value(QStringLiteral("jobs")).toArray()) {
        const QJsonObject job = value.toObject();
        if (job.value(QStringLiteral("status")).toString() == QLatin1String("queued")) {
            m_queueRunIds.append(job.value(QStringLiteral("id")).toString());
        }
    }
    const QString program = m_session.widevideoExe().isEmpty() ? SessionHost::defaultWidevideoPath()
                                                             : m_session.widevideoExe();
    m_queueWorker->setProcessChannelMode(QProcess::MergedChannels);
    m_queueWorker->setProgram(program);
    m_queueWorker->setArguments({QStringLiteral("queue"), m_session.sessionDir(),
                                 QStringLiteral("run")});
    m_queueWorker->start();
    if (!m_queueWorker->waitForStarted(3000)) {
        statusBar()->showMessage(QStringLiteral("Could not start the render worker"), 6000);
        return;
    }
    m_queuePollTimer.start();
    refreshQueueList();
    statusBar()->showMessage(QStringLiteral("Render queue started in the background"), 5000);
}

void MainWindow::onQueueWorkerFinished(int exitCode) {
    m_queuePollTimer.stop();
    refreshQueue();
    refreshAll(false);
    statusBar()->showMessage(
        exitCode == 0 ? QStringLiteral("Render queue finished")
                      : QStringLiteral("Render queue worker exited with code %1").arg(exitCode),
        6000);
    announceQueueOutcome(exitCode);
}

void MainWindow::announceQueueOutcome(int exitCode) {
    if (m_queueRunIds.isEmpty()) {
        return;
    }
    const QJsonArray jobs = m_queueState.value(QStringLiteral("jobs")).toArray();
    QHash<QString, QJsonObject> byId;
    for (const QJsonValue &value : jobs) {
        const QJsonObject job = value.toObject();
        byId.insert(job.value(QStringLiteral("id")).toString(), job);
    }
    int completed = 0;
    int failed = 0;
    int cancelled = 0;
    int missing = 0;
    QString folder;
    for (const QString &id : m_queueRunIds) {
        const auto it = byId.constFind(id);
        if (it == byId.constEnd()) {
            ++missing;
            continue;
        }
        const QJsonObject job = it.value();
        const QString status = job.value(QStringLiteral("status")).toString();
        if (status == QLatin1String("completed")) {
            ++completed;
            const QString jobFolder = queueOutputFolder(job);
            if (!jobFolder.isEmpty()) {
                folder = jobFolder;
            }
        } else if (status == QLatin1String("failed")) {
            ++failed;
        } else if (status == QLatin1String("cancelled")) {
            ++cancelled;
        }
    }
    m_queueRunIds.clear();
    const bool issues = failed > 0 || cancelled > 0 || exitCode != 0 || missing > 0;
    const QString title = issues ? QStringLiteral("Render finished with issues")
                                 : QStringLiteral("Render complete");
    QStringList parts;
    if (completed > 0) {
        parts << QStringLiteral("%1 completed").arg(completed);
    }
    if (failed > 0) {
        parts << QStringLiteral("%1 failed").arg(failed);
    }
    if (cancelled > 0) {
        parts << QStringLiteral("%1 cancelled").arg(cancelled);
    }
    if (issues && parts.isEmpty()) {
        parts << QStringLiteral("worker exited with code %1").arg(exitCode);
    } else if (parts.isEmpty()) {
        parts << QStringLiteral("no jobs were processed");
    }
    const QString detail = parts.join(QStringLiteral(", "));
    if (folder.isEmpty()) {
        folder = m_session.sessionDir();
    }
    showToastWithAction(title, detail, folder.isEmpty() ? QString() : QStringLiteral("Open Folder"),
                        folder);
    if (m_toast) {
        m_toast->setAccessibleName(QStringLiteral("%1. %2").arg(title, detail));
        QAccessibleEvent event(m_toast, QAccessible::Alert);
        QAccessible::updateAccessibility(&event);
    }
}

bool MainWindow::runQueueSync(QString *output) {
    if (m_session.sessionDir().isEmpty()) {
        return false;
    }
    stopPlayback();
    refreshQueue();
    m_queueRunIds.clear();
    for (const QJsonValue &value : m_queueState.value(QStringLiteral("jobs")).toArray()) {
        const QJsonObject job = value.toObject();
        if (job.value(QStringLiteral("status")).toString() == QLatin1String("queued")) {
            m_queueRunIds.append(job.value(QStringLiteral("id")).toString());
        }
    }
    const QString program = m_session.widevideoExe().isEmpty() ? SessionHost::defaultWidevideoPath()
                                                             : m_session.widevideoExe();
    QProcess process;
    ProcessUtil::hideChildWindow(process);
    process.setProcessChannelMode(QProcess::MergedChannels);
    process.setProgram(program);
    process.setArguments({QStringLiteral("queue"), m_session.sessionDir(), QStringLiteral("run")});
    process.start();
    if (!process.waitForStarted(5000)) {
        if (output) {
            *output = QStringLiteral("could not start %1").arg(program);
        }
        return false;
    }
    while (process.state() != QProcess::NotRunning) {
        process.waitForFinished(200);
    }
    const QString text = QString::fromLocal8Bit(process.readAll());
    if (output) {
        *output = text;
    }
    const bool ok = process.exitStatus() == QProcess::NormalExit && process.exitCode() == 0;
    const bool refreshOk = refreshQueue();
    refreshAll(false);
    announceQueueOutcome(process.exitCode());
    return ok && refreshOk;
}

void MainWindow::prevMarker() {
    const QJsonArray markers = m_status.value(QStringLiteral("markers")).toArray();
    int best = -1;
    for (const QJsonValue &value : markers) {
        const int frame = value.toObject().value(QStringLiteral("frame")).toInt();
        if (frame < m_playhead && frame > best) {
            best = frame;
        }
    }
    if (best < 0) {
        statusBar()->showMessage(QStringLiteral("No marker before the playhead"), 3000);
        return;
    }
    m_timeline->setPlayhead(best);
    onPlayheadChanged(best);
}

void MainWindow::nextMarker() {
    const QJsonArray markers = m_status.value(QStringLiteral("markers")).toArray();
    int best = -1;
    for (const QJsonValue &value : markers) {
        const int frame = value.toObject().value(QStringLiteral("frame")).toInt();
        if (frame > m_playhead && (best < 0 || frame < best)) {
            best = frame;
        }
    }
    if (best < 0) {
        statusBar()->showMessage(QStringLiteral("No marker after the playhead"), 3000);
        return;
    }
    m_timeline->setPlayhead(best);
    onPlayheadChanged(best);
}

// ---------------------------------------------------------------------------
// Actions & status

void MainWindow::updateActions() {
    const bool hasSession = !m_session.sessionDir().isEmpty();
    const int undoDepth = m_status.value(QStringLiteral("undo_depth")).toInt();
    const int redoDepth = m_status.value(QStringLiteral("redo_depth")).toInt();
    const bool hasClip = hasSession && !m_timeline->selectedClipObject().isEmpty();
    const bool hasTimeline = hasSession && m_status.value(QStringLiteral("duration_frames")).toInt() > 0;
    const bool editable = hasSession && !m_readOnly;
    m_actUndo->setEnabled(editable && undoDepth > 0);
    m_actRedo->setEnabled(editable && redoDepth > 0);
    // Name the operation the engine will undo or redo next. Undo and redo
    // records chain their own prefixes, so strip any number of them.
    auto stripLabel = [](QString label) {
        label = label.trimmed();
        for (;;) {
            bool stripped = false;
            for (const QString &prefix : {QStringLiteral("Undo:"), QStringLiteral("Redo:")}) {
                if (label.startsWith(prefix, Qt::CaseInsensitive)) {
                    label = label.mid(prefix.size()).trimmed();
                    stripped = true;
                }
            }
            if (!stripped) {
                return label;
            }
        }
    };
    const QString undoName = stripLabel(m_status.value(QStringLiteral("undo_label")).toString());
    const QString redoName = stripLabel(m_status.value(QStringLiteral("redo_label")).toString());
    m_actUndo->setText(undoName.isEmpty() ? QStringLiteral("Undo")
                                          : QStringLiteral("Undo %1").arg(undoName));
    m_actRedo->setText(redoName.isEmpty() ? QStringLiteral("Redo")
                                          : QStringLiteral("Redo %1").arg(redoName));
    m_actRender->setEnabled(hasSession);
    if (m_actImportEdl) {
        m_actImportEdl->setEnabled(editable);
    }
    if (m_actImportFcpxml) {
        m_actImportFcpxml->setEnabled(editable);
    }
    if (m_actExportEdl) {
        m_actExportEdl->setEnabled(hasSession);
    }
    if (m_actExportFcpxml) {
        m_actExportFcpxml->setEnabled(hasSession);
    }
    if (m_actStyleMenu) {
        m_actStyleMenu->setEnabled(hasSession && !m_readOnly);
    }
    if (m_actCopyStyle) {
        m_actCopyStyle->setEnabled(hasSession && !m_readOnly);
    }
    if (m_actRecutMenu) {
        m_actRecutMenu->setEnabled(hasSession && !m_readOnly);
    }
    if (m_actRecutReference) {
        m_actRecutReference->setEnabled(hasSession && !m_readOnly);
    }
    if (m_actProxies) {
        m_actProxies->setEnabled(hasSession && !m_readOnly);
        m_actProxies->setToolTip(
            m_proxyMissing > 0
                ? QStringLiteral("Build %1 editing proxy(ies) for bin media (originals are never modified)")
                      .arg(m_proxyMissing)
                : QStringLiteral("Editing proxies for preview; originals are never modified"));
    }
    if (m_actUseProxies) {
        m_actUseProxies->setEnabled(hasSession);
    }
    if (m_btnRunQueue) {
        m_btnRunQueue->setEnabled(hasSession && !m_readOnly && !m_readOnly
                                  && m_queueState.value(QStringLiteral("counts")).toObject()
                                         .value(QStringLiteral("queued")).toInt() > 0
                                  && !(m_queueWorker && m_queueWorker->state() != QProcess::NotRunning));
    }
    if (m_btnCancelQueue) {
        const QListWidgetItem *queueItem = m_queueList ? m_queueList->currentItem() : nullptr;
        const QString queueStatus = queueItem
            ? queueItem->data(Qt::UserRole + 1).toString()
            : QString();
        const bool cancellableSelected = queueItem
            && (queueStatus == QLatin1String("queued")
                || queueStatus == QLatin1String("running"))
            && !m_readOnly;
        m_btnCancelQueue->setEnabled(hasSession && cancellableSelected);
    }
    m_actSplit->setEnabled(editable && hasClip);
    m_actLift->setEnabled(editable && hasClip);
    m_actExtract->setEnabled(editable && hasClip);
    m_actDuplicate->setEnabled(editable && hasClip);
    m_actNudgeLeft->setEnabled(editable && hasClip);
    m_actNudgeRight->setEnabled(editable && hasClip);
    m_actMoveTrackUp->setEnabled(editable && hasClip);
    m_actMoveTrackDown->setEnabled(editable && hasClip);
    // Insert/Overwrite enable state is owned by refreshSourceControls() below,
    // which also knows whether the selected source has frames.
    m_actAddMarker->setEnabled(editable && hasTimeline);
    m_actRemoveMarker->setEnabled(editable && hasTimeline);
    if (m_actAddTitle) {
        const QString activeTrackId = m_timeline->activeTrack();
        const QString activeKind = findTrackObject(m_status, activeTrackId)
                                       .value(QStringLiteral("kind")).toString();
        m_actAddTitle->setEnabled(editable && hasSession && !activeTrackId.isEmpty()
                                  && activeKind != QStringLiteral("audio"));
    }
    if (m_actEditTitle) {
        m_actEditTitle->setEnabled(editable && hasClip && !selectedTitleSource().isEmpty());
    }
    if (m_actToggleFavorite) {
        m_actToggleFavorite->setEnabled(editable && !selectedSourceId().isEmpty());
    }
    if (m_actEditKeywords) {
        m_actEditKeywords->setEnabled(editable && !selectedSourceId().isEmpty());
    }
    if (m_btnFavorite) {
        m_btnFavorite->setEnabled(editable && !selectedSourceId().isEmpty());
    }
    if (m_btnKeywords) {
        m_btnKeywords->setEnabled(editable && !selectedSourceId().isEmpty());
    }
    m_actPlay->setEnabled(hasTimeline);
    m_actAddEffect->setEnabled(editable && (hasClip || !m_timeline->activeTrack().isEmpty()));
    m_actEditEffect->setEnabled(editable && m_effectsList->currentItem() != nullptr);
    m_actRemoveEffect->setEnabled(editable && m_effectsList->currentItem() != nullptr);
    m_actAddTransition->setEnabled(editable);
    if (m_actJlCut) {
        m_actJlCut->setEnabled(editable);
    }
    for (QDoubleSpinBox *box : m_mixGain) {
        if (box) {
            box->setEnabled(editable);
        }
    }
    for (QDoubleSpinBox *box : m_mixPan) {
        if (box) {
            box->setEnabled(editable);
        }
    }
    for (QCheckBox *box : m_mixMute) {
        if (box) {
            box->setEnabled(editable);
        }
    }
    if (m_actSettings) {
        m_actSettings->setEnabled(editable);
    }
    if (m_actSnapshot) {
        m_actSnapshot->setEnabled(editable);
    }
    refreshSourceControls();
}

void MainWindow::updateStatusBar() {
    if (m_session.sessionDir().isEmpty()) {
        m_lblRevision->setText(QStringLiteral("No session"));
        m_lblHistory->clear();
        m_lblDuration->clear();
        m_lblMode->clear();
        m_lblSelection->clear();
        if (m_lblSaveState) {
            m_lblSaveState->clear();
            m_lblSaveState->setToolTip(QString());
        }
        return;
    }
    updateSaveStateLabel();
    m_lblRevision->setText(QStringLiteral("rev %1").arg(m_status.value(QStringLiteral("revision")).toInt()));
    m_lblHistory->setText(QStringLiteral("undo %1 / redo %2")
                              .arg(m_status.value(QStringLiteral("undo_depth")).toInt())
                              .arg(m_status.value(QStringLiteral("redo_depth")).toInt()));
    QString durationText = QStringLiteral("duration %1 frames   markers %2")
                               .arg(m_status.value(QStringLiteral("duration_frames")).toInt())
                               .arg(m_status.value(QStringLiteral("markers")).toArray().size());
    if (m_timeline->isZoomed()) {
        durationText += QStringLiteral("   zoom %1x  view %2–%3")
                            .arg(m_timeline->totalFrames() / qMax(1.0, m_timeline->viewFrames()), 0, 'f', 1)
                            .arg(qRound(m_timeline->viewStart()))
                            .arg(qRound(m_timeline->viewStart() + m_timeline->viewFrames()));
    }
    m_lblDuration->setText(durationText);
    // The AI mode already shows in the strip combo; the status bar only adds
    // the pending approval count.
    m_lblMode->setText(QStringLiteral("pending approvals %1")
                           .arg(m_pendingApprovals.size()));
    if (m_selectedClip.isEmpty()) {
        m_lblSelection->setText(QStringLiteral("no clip selected"));
    } else if (m_selectedClips.size() > 1) {
        m_lblSelection->setText(QStringLiteral("%1 clips selected (%2 / %3)")
                                    .arg(m_selectedClips.size())
                                    .arg(m_selectedTrack, m_selectedClip));
    } else {
        m_lblSelection->setText(QStringLiteral("%1 / %2").arg(m_selectedTrack, m_selectedClip));
    }
    if (m_timecodeEdit && !m_timecodeEdit->hasFocus()) {
        m_timecodeEdit->setText(Timecode::format(m_playhead, projectFps()));
    }
    const QJsonObject profile = m_status.value(QStringLiteral("profile")).toObject();
    const int profileW = profile.value(QStringLiteral("width")).toInt();
    const int profileH = profile.value(QStringLiteral("height")).toInt();
    const QString meta = profileW > 0 && profileH > 0
        ? QStringLiteral("%1×%2 %3p").arg(profileW).arg(profileH).arg(qRound(projectFps()))
        : QStringLiteral("Stereo");
    setElidedLabelText(m_viewerMeta, meta + QStringLiteral(", Stereo"));
    if (m_viewerProjectDoc) {
        const QString dir = m_session.sessionDir();
        setElidedLabelText(m_viewerProjectDoc, dir.isEmpty() ? QString() : QFileInfo(dir).fileName());
    }
}

void MainWindow::chooseProject() {
    const QString filter = QStringLiteral("Kdenlive Project (*.kdenlive);;All Files (*)");
    const QString file = QFileDialog::getOpenFileName(
        this, QStringLiteral("Open Kdenlive Project"), importDir(QStringLiteral("project")), filter);
    if (file.isEmpty()) {
        return;
    }
    rememberImportDir(QStringLiteral("project"), file);
    QString error;
    if (!openProject(file, &error)) {
        QMessageBox::warning(this, QStringLiteral("Open Project"), error);
    }
}

void MainWindow::runSmoke(const QString &screenshotPath) {
    QTextStream out(stdout);
    const bool editorFocusOk = m_timeline
        && (QApplication::focusWidget() == m_timeline
            || m_timeline->isAncestorOf(QApplication::focusWidget()));
    refreshAll(false);
    if (m_status.isEmpty()) {
        out << "SMOKE_FAIL no session status\n";
        QApplication::exit(2);
        return;
    }
    const int duration = m_status.value(QStringLiteral("duration_frames")).toInt();
    const bool dirtyCleanAtOpen = !isDirty() && m_savedRevision >= 0
        && m_savedRevision == m_status.value(QStringLiteral("revision")).toInt(-1);

    // QoL: the save-state tooltip names the autosave file and its interval.
    updateSaveStateLabel();
    const bool saveTooltipOk = m_lblSaveState
        && m_lblSaveState->toolTip().contains(QStringLiteral("Autosave file: "))
        && m_lblSaveState->toolTip().contains(QStringLiteral("autosave.kdenlive"))
        && m_lblSaveState->toolTip().contains(QStringLiteral("(every "));

    // QoL: a pending AI approval highlights the clips and tracks it touches and
    // moves the playhead to its first change once, not on every refresh.
    refreshApprovals();
    const bool approvalHighlightOk = m_timeline->approvalHighlightClipCount() > 0
        && m_timeline->approvalHighlightTrackCount() > 0;
    m_playhead = 100;
    m_timeline->setPlayhead(100);
    refreshApprovals();
    const bool approvalJumpOnceOk = m_timeline->playhead() == 100 && m_playhead == 100;
    m_approvalPreviewId.clear();
    refreshApprovals();
    const bool approvalJumpOk = m_playhead == 250 && m_timeline->playhead() == 250
        && m_timeline->approvalHighlightFrame() == 250 && !m_approvalPreviewId.isEmpty();
    m_playhead = 100;
    m_timeline->setPlayhead(100);

    // Approvals: smoke.ps1 seeds one pending AI edit (a split queued in
    // suggest_only mode). Approve it here, verify it landed in the project and
    // the journal, then unwind it.
    const int pendingBeforeApprove = m_pendingApprovals.size();
    const QString approvalId = m_approvalsList->count() > 0
        ? m_approvalsList->item(0)->data(Qt::UserRole).toString()
        : QString();
    approveSelected();
    const int pendingAfterApprove = m_pendingApprovals.size();
    auto v1ClipCount = [this]() {
        return findTrackObject(m_status, QStringLiteral("v1")).value(QStringLiteral("clips")).toArray().size();
    };
    auto v1HasClip = [this](const QString &clipId) {
        const QJsonArray clips = findTrackObject(m_status, QStringLiteral("v1")).value(QStringLiteral("clips")).toArray();
        for (const QJsonValue &value : clips) {
            if (value.toObject().value(QStringLiteral("id")).toString() == clipId) {
                return true;
            }
        }
        return false;
    };
    const int v1ClipsAfterApprove = v1ClipCount();
    const bool aiClipPresent = v1HasClip(QStringLiteral("ai-right"));
    undo();
    const int v1ClipsAfterApproveUndo = v1ClipCount();

    // AI mode selector: switch to co_edit and back to suggest_only.
    const QString modeInitial = m_status.value(QStringLiteral("mode")).toString();
    setSessionMode(QStringLiteral("co_edit"));
    const QString modeCoEdit = m_status.value(QStringLiteral("mode")).toString();
    setSessionMode(QStringLiteral("suggest_only"));
    const QString modeSuggest = m_status.value(QStringLiteral("mode")).toString();

    // ---- Shell 2.0: open-time recovery, recovery dialog, theme, timecode,
    // command palette, shortcuts and project settings ----------------------
    // smoke.ps1 appends a torn journal tail before launch; openSession detects
    // it, takes the Recover path headlessly and cleans the session up.
    const bool recoveredOnOpen = m_recoveredOnOpen;
    const QJsonObject recoveryNow = fetchRecovery();
    const bool recoveryClean = !recoveryNow.value(QStringLiteral("pending")).toBool()
        && recoveryNow.value(QStringLiteral("torn_journal_bytes")).toInt() == 0
        && recoveryNow.value(QStringLiteral("working_stale")).toBool() == false
        && recoveryNow.value(QStringLiteral("stale_temp_files")).toArray().isEmpty();
    const QString recoveryText = recoverySummaryText(recoveryNow);
    const bool recoveryTextOk = recoveryText.contains(QStringLiteral("Revision"))
        && recoveryText.contains(QStringLiteral("Archived backups"))
        && recoveryText.contains(QStringLiteral("Named snapshots"));

    // Main M6: open-time recovery archived the pre-crash autosave under
    // backups/; the Snapshots tab must list it, select it, show a notice and
    // enable Reopen Archived Copy before any other edit or session switch.
    const QString recoveredArchive = m_recoveredArchive;
    // Archived autosaves are named autosave-rev-<N>.kdenlive (with -2, -3, ...
    // when the name was already taken); the reopened copy keeps the project
    // revision recorded in that XML, not the current journal's revision.
    int archivedRevision = 0;
    const int revOffset = recoveredArchive.indexOf(QStringLiteral("autosave-rev-"));
    if (revOffset >= 0) {
        const QString revDigits = recoveredArchive.mid(revOffset + 13);
        int len = 0;
        while (len < revDigits.size() && revDigits.at(len).isDigit()) {
            ++len;
        }
        archivedRevision = revDigits.left(len).toInt();
    }
    bool archiveListed = false;
    bool archiveSelected = false;
    for (int row = 0; row < m_backupsList->count(); ++row) {
        QListWidgetItem *item = m_backupsList->item(row);
        if (!recoveredArchive.isEmpty()
            && item->data(Qt::UserRole).toString() == recoveredArchive) {
            archiveListed = true;
            archiveSelected = m_backupsList->currentItem() == item;
        }
    }
    const QStringList recoveryBackups =
        recoveryNow.value(QStringLiteral("backups")).toVariant().toStringList();
    const bool archiveInRecovery = !recoveredArchive.isEmpty()
        && recoveryBackups.contains(recoveredArchive);
    const bool archiveNotice = !recoveredArchive.isEmpty() && m_backupNotice
        && !m_backupNotice->isHidden()
        && m_backupNotice->text().contains(recoveredArchive)
        && m_backupNotice->text().contains(QStringLiteral("Reopen Archived Copy"));
    const bool archiveButtonEnabled = m_btnReopenBackup && m_btnReopenBackup->isEnabled();
    const bool recoveryArchiveListed = archiveInRecovery && archiveListed && archiveSelected
        && archiveNotice && archiveButtonEnabled;

    QJsonObject syntheticRecovery{
        {QStringLiteral("pending"), true},
        {QStringLiteral("revision"), 7},
        {QStringLiteral("journal_entries"), 7},
        {QStringLiteral("note"), QStringLiteral("torn journal tail")},
        {QStringLiteral("autosave"), QJsonObject{{QStringLiteral("revision"), 6}}},
        {QStringLiteral("autosave_current"), false},
        {QStringLiteral("torn_journal_bytes"), 12},
        {QStringLiteral("stale_temp_files"), QJsonArray{QStringLiteral("project.kdenlive.tmp")}},
        {QStringLiteral("working_stale"), true},
        {QStringLiteral("backups"), QJsonArray{QStringLiteral("project-20261219-101010.kdenlive")}},
        {QStringLiteral("snapshots"), QJsonArray()},
        {QStringLiteral("lock"), QJsonObject{{QStringLiteral("stale"), true}, {QStringLiteral("pid"), 4242}}},
    };
    RecoveryDialog recoveryDlg(syntheticRecovery, this);
    const bool recoveryDialogText = recoveryDlg.summaryText().contains(QStringLiteral("torn journal tail"))
        && recoveryDlg.summaryText().contains(QStringLiteral("PID 4242"))
        && recoveryDlg.summaryText().contains(QStringLiteral("project.kdenlive.tmp"))
        && recoveryDlg.summaryText().contains(QStringLiteral("behind the journal"));
    recoveryDlg.readOnlyButton()->click();
    const bool recoveryDialogReadOnly = recoveryDlg.choice() == RecoveryDialog::ReadOnly;

    // WCAG body-text contrast (4.5:1) for every palette surface paired with
    // the body-text tokens in either theme, including alternating rows,
    // headers, chips, hover and soft-accent states. The viewer is excluded
    // because it stays dark and uses inverse text in both themes.
    const auto contrastOkForCurrentTheme = [] {
        const Theme::Colors &c = Theme::colors();
        const QColor surfaces[] = {
            c.windowBg, c.panelBg, c.panelAlt, c.rowEven, c.rowOdd,
            c.headerBg, c.headerActive, c.accentSoft, c.chipBg, c.inputBg,
            c.hoverBg, c.cardBg, c.rulerBg, c.trackBg,
        };
        for (const QColor &surface : surfaces) {
            if (Theme::contrastRatio(c.text, surface) < 4.5
                || Theme::contrastRatio(c.textDim, surface) < 4.5
                || Theme::contrastRatio(c.textFaint, surface) < 4.5) {
                return false;
            }
        }
        return true;
    };
    setThemeDark(false);
    const bool lightApplied = !isThemeDark() && !Theme::isDark();
    const bool lightContrastOk = contrastOkForCurrentTheme();
    setThemeDark(true);
    const bool themeBack = isThemeDark() && Theme::isDark();
    const bool darkContrastOk = contrastOkForCurrentTheme();

    const bool tcValid = gotoTimecode(QStringLiteral("00:00:04:00"));
    const int tcFrame = m_playhead;
    const bool tcBare = gotoTimecode(QStringLiteral("150"));
    const int tcBareFrame = m_playhead;
    const bool tcInvalid = !gotoTimecode(QStringLiteral("not a timecode"));
    m_playhead = 0;
    m_timeline->setPlayhead(0);
    updateStatusBar();

    CommandPaletteDialog palette(m_commands, this);
    const int paletteAll = palette.visibleCount();
    palette.setFilter(QStringLiteral("render"));
    const bool paletteRender = palette.selectedId() == QStringLiteral("file.render")
        && palette.selectedAction() == m_actRender;
    palette.setFilter(QStringLiteral("dark theme"));
    const bool paletteTheme = palette.selectedId() == QStringLiteral("view.dark_theme")
        && palette.selectedAction() == m_actTheme;
    palette.setFilter(QStringLiteral("zzzz-no-such-command"));
    const int paletteEmpty = palette.visibleCount();

    ShortcutsDialog shortcutsDlg(m_commands, this);
    const QKeySequence splitOriginal = shortcutsDlg.sequenceFor(QStringLiteral("edit.split"));
    shortcutsDlg.setSequence(QStringLiteral("edit.split"), QKeySequence(QStringLiteral("Ctrl+Alt+K")));
    const QHash<QString, QString> shortcutOverrides = shortcutsDlg.overrides();
    const bool shortcutRebind = shortcutOverrides.value(QStringLiteral("edit.split")) == QStringLiteral("Ctrl+Alt+K");
    applyShortcutOverridesMap(shortcutOverrides);
    const bool shortcutApplied = m_actSplit->shortcut() == QKeySequence(QStringLiteral("Ctrl+Alt+K"));
    applyShortcutOverridesMap(QHash<QString, QString>{
        {QStringLiteral("edit.split"), splitOriginal.toString(QKeySequence::PortableText)}});
    const bool shortcutRestored = m_actSplit->shortcut() == splitOriginal;

    const QJsonObject originalProfile = m_status.value(QStringLiteral("profile")).toObject();
    SettingsDialog settingsDlg(m_widevideoExe, originalProfile, true, this);
    auto *settingsTheme = settingsDlg.findChild<QComboBox *>(QStringLiteral("settingsTheme"));
    const bool settingsThemeOk = settingsTheme && settingsTheme->count() == 3
        && settingsDlg.findChild<QComboBox *>(QStringLiteral("settingsDefaultAspect")) != nullptr
        && settingsDlg.findChild<QComboBox *>(QStringLiteral("settingsDefaultResolution")) != nullptr
        && settingsDlg.findChild<QComboBox *>(QStringLiteral("settingsDefaultFps")) != nullptr
        && settingsDlg.findChild<QComboBox *>(QStringLiteral("settingsProjectPreset")) != nullptr
        && settingsDlg.findChild<QSpinBox *>(QStringLiteral("settingsProjectWidth")) != nullptr
        && settingsDlg.findChild<QCheckBox *>(QStringLiteral("settingsSkip")) != nullptr
        && settingsDlg.findChild<QLineEdit *>(QStringLiteral("settingsWidevideo")) != nullptr;
    auto *settingsGeneralButton = settingsDlg.findChild<QPushButton *>(QStringLiteral("settingsCategoryGeneral"));
    auto *settingsProjectButton = settingsDlg.findChild<QPushButton *>(QStringLiteral("settingsCategoryProject"));
    auto *settingsAppearanceButton = settingsDlg.findChild<QPushButton *>(QStringLiteral("settingsCategoryAppearance"));
    auto *settingsPages = settingsDlg.findChild<QStackedWidget *>(QStringLiteral("settingsPages"));
    bool settingsCategoriesOk = settingsGeneralButton && settingsProjectButton && settingsAppearanceButton
        && settingsPages && settingsPages->count() == 3
        && settingsDlg.findChild<QFrame *>(QStringLiteral("settingsCategoryDivider")) != nullptr
        && settingsDlg.findChild<QFrame *>(QStringLiteral("settingsFooterDivider")) != nullptr
        && settingsGeneralButton->isChecked() && settingsPages->currentIndex() == 0;
    if (settingsCategoriesOk) {
        settingsProjectButton->click();
        settingsCategoriesOk = settingsPages->currentIndex() == 1
            && settingsProjectButton->isChecked() && !settingsGeneralButton->isChecked();
        settingsAppearanceButton->click();
        settingsCategoriesOk = settingsCategoriesOk && settingsPages->currentIndex() == 2
            && settingsAppearanceButton->isChecked();
        settingsGeneralButton->click();
        settingsCategoriesOk = settingsCategoriesOk && settingsPages->currentIndex() == 0
            && settingsGeneralButton->isChecked();
        settingsProjectButton->click();
    }
    // QoL batch G: Settings search filters categories and rows, reset buttons
    // ask for confirmation, System theme follows the OS, and compact density
    // tightens the timeline, panel margins and toolbar stylesheet.
    bool settingsSearchOk = false;
    bool settingsResetOk = false;
    bool systemThemeOk = false;
    bool compactDensityOk = false;
    {
        SettingsDialog qolSettings(m_widevideoExe, originalProfile, true, this);
        auto *qolTheme = qolSettings.findChild<QComboBox *>(QStringLiteral("settingsTheme"));
        auto *qolDensity = qolSettings.findChild<QComboBox *>(QStringLiteral("settingsDensity"));
        auto *qolSearch = qolSettings.findChild<QLineEdit *>(QStringLiteral("settingsSearch"));
        auto *qolNoResults = qolSettings.findChild<QLabel *>(QStringLiteral("settingsNoResults"));
        const bool combosOk = qolTheme && qolTheme->findData(QStringLiteral("system")) >= 0
            && qolTheme->findData(QStringLiteral("dark")) >= 0
            && qolTheme->findData(QStringLiteral("light")) >= 0
            && qolDensity && qolDensity->findData(QStringLiteral("compact")) >= 0
            && qolDensity->findData(QStringLiteral("comfortable")) >= 0 && qolSearch;
        const int allCategories = qolSettings.visibleCategoryCount();
        const int allRows = qolSettings.visibleRowCount();
        qolSettings.setSearchText(QStringLiteral("theme"));
        settingsSearchOk = combosOk && allCategories == 3 && allRows > 0
            && qolSettings.visibleCategoryCount() >= 1
            && qolSettings.visibleCategoryCount() < allCategories
            && qolSettings.visibleRowCount() > 0
            && qolSettings.visibleRowCount() < allRows;
        qolSettings.setSearchText(QStringLiteral("zzzz-no-such-setting"));
        settingsSearchOk = settingsSearchOk && qolSettings.visibleCategoryCount() == 0
            && qolSettings.visibleRowCount() == 0
            && qolNoResults && qolNoResults->isVisibleTo(&qolSettings)
            && qolNoResults->text().contains(QStringLiteral("zzzz-no-such-setting"));
        qolSettings.setSearchText(QString());
        settingsSearchOk = settingsSearchOk
            && qolSettings.visibleCategoryCount() == allCategories
            && qolSettings.visibleRowCount() == allRows
            && qolNoResults && !qolNoResults->isVisibleTo(&qolSettings);

        auto *qolAppearanceButton =
            qolSettings.findChild<QPushButton *>(QStringLiteral("settingsCategoryAppearance"));
        auto *qolProjectButton =
            qolSettings.findChild<QPushButton *>(QStringLiteral("settingsCategoryProject"));
        auto *qolResetCategory =
            qolSettings.findChild<QPushButton *>(QStringLiteral("settingsResetCategory"));
        auto *qolResetAll =
            qolSettings.findChild<QPushButton *>(QStringLiteral("settingsResetAll"));
        auto *qolConfirmBar =
            qolSettings.findChild<QFrame *>(QStringLiteral("settingsResetConfirm"));
        auto *qolConfirmLabel =
            qolSettings.findChild<QLabel *>(QStringLiteral("settingsResetConfirmLabel"));
        auto *qolConfirmYes =
            qolSettings.findChild<QPushButton *>(QStringLiteral("settingsResetConfirmYes"));
        if (qolAppearanceButton && qolProjectButton && qolResetCategory && qolResetAll
            && qolConfirmBar && qolConfirmLabel && qolConfirmYes) {
            qolSettings.setThemePreference(QStringLiteral("dark"));
            qolSettings.setDensity(QStringLiteral("compact"));
            qolAppearanceButton->click();
            qolResetCategory->click();
            const bool confirmShown = !qolConfirmBar->isHidden()
                && qolConfirmLabel->text().contains(QStringLiteral("Appearance"));
            qolConfirmYes->click();
            const bool categoryReset = qolConfirmBar->isHidden()
                && qolSettings.themePreference() == QStringLiteral("system")
                && qolSettings.density() == QStringLiteral("comfortable");
            qolSettings.setThemePreference(QStringLiteral("dark"));
            qolProjectButton->click();
            const int originalWidth = originalProfile.value(QStringLiteral("width")).toInt();
            const int originalHeight = originalProfile.value(QStringLiteral("height")).toInt();
            qolSettings.setResolution(640, 360);
            qolResetAll->click();
            const bool allConfirm = !qolConfirmBar->isHidden()
                && qolConfirmLabel->text().contains(QStringLiteral("Reset every setting"));
            qolConfirmYes->click();
            const QJsonObject afterAll = qolSettings.profile();
            settingsResetOk = confirmShown && categoryReset && allConfirm
                && qolConfirmBar->isHidden()
                && qolSettings.themePreference() == QStringLiteral("system")
                && qolSettings.density() == QStringLiteral("comfortable")
                && afterAll.value(QStringLiteral("width")).toInt() == originalWidth
                && afterAll.value(QStringLiteral("height")).toInt() == originalHeight;
        }
    }
    {
        auto *app = qobject_cast<QApplication *>(QCoreApplication::instance());
        const Qt::ColorScheme scheme = QGuiApplication::styleHints()
            ? QGuiApplication::styleHints()->colorScheme() : Qt::ColorScheme::Unknown;
        const bool expectedDark = scheme != Qt::ColorScheme::Light;
        if (app) {
            Theme::applyPreference(*app, QStringLiteral("system"), false);
        }
        systemThemeOk = app && Theme::resolveDark(QStringLiteral("system")) == expectedDark
            && Theme::resolveDark(QStringLiteral("light")) == false
            && Theme::resolveDark(QStringLiteral("dark")) == true
            && Theme::isDark() == expectedDark;

        const int comfortableTrack = m_timeline->trackHeight();
        const int comfortableRuler = m_timeline->rulerHeight();
        const bool comfortableMargin = Theme::panelMargin() == 8;
        applyThemeAppearance(true, true, QString());
        bool compactMargins = true;
        int panelLayouts = 0;
        for (QLayout *layout : findChildren<QLayout *>()) {
            if (!layout || !layout->property("panelLayout").toBool()) {
                continue;
            }
            ++panelLayouts;
            const int base = layout->property("panelComfortable").toInt();
            const int expected = qMax(3, (base > 0 ? base : 8) - 3);
            compactMargins = compactMargins
                && layout->contentsMargins().left() == expected
                && layout->contentsMargins().top() == expected;
        }
        const bool compactSheet = app
            && app->styleSheet().contains(QStringLiteral("Compact density"));
        compactDensityOk = comfortableTrack > 36 && comfortableRuler > 32
            && comfortableMargin && Theme::compactDensity() && Theme::panelMargin() == 5
            && m_timeline->trackHeight() == 36 && m_timeline->rulerHeight() == 32
            && panelLayouts > 0 && compactMargins && compactSheet;
        applyThemeAppearance(true, false, QString());
        compactDensityOk = compactDensityOk && !Theme::compactDensity()
            && Theme::panelMargin() == 8 && m_timeline->trackHeight() == comfortableTrack
            && m_timeline->rulerHeight() == comfortableRuler && app
            && !app->styleSheet().contains(QStringLiteral("Compact density"));
    }
    // Modal dialogs dim the editor behind them through the app-wide scrim.
    bool modalScrimOk = false;
    {
        QDialog scrimProbe(this);
        scrimProbe.setObjectName(QStringLiteral("scrimProbe"));
        scrimProbe.setModal(true);
        scrimProbe.resize(200, 120);
        scrimProbe.show();
        QCoreApplication::processEvents();
        QWidget *scrim = findChild<QWidget *>(QStringLiteral("modalScrim"));
        modalScrimOk = scrim && scrim->isVisible() && scrim->geometry() == rect()
            && scrim->testAttribute(Qt::WA_TransparentForMouseEvents);
        scrimProbe.hide();
        QCoreApplication::processEvents();
        QWidget *afterScrim = findChild<QWidget *>(QStringLiteral("modalScrim"));
        modalScrimOk = modalScrimOk && (!afterScrim || !afterScrim->isVisible());
    }
    // Every app dialog is frameless with the editor's traffic-light bar, and
    // Settings uses the app name as its window title so its content heading is
    // the only Settings label.
    const bool dialogChromeOk = settingsDlg.windowTitle() == QStringLiteral("wide.video")
        && settingsDlg.windowFlags().testFlag(Qt::FramelessWindowHint)
        && settingsDlg.findChild<QWidget *>(QStringLiteral("dialogTitleBar")) != nullptr
        && recoveryDlg.windowFlags().testFlag(Qt::FramelessWindowHint)
        && palette.windowFlags().testFlag(Qt::FramelessWindowHint);

    // Accessibility pass, static half: traffic lights are real Tab-focusable
    // buttons layered over the painted circles, the timeline has an accessible
    // name and state description, and the keyboard clip moves are Edit menu
    // actions with their own shortcuts.
    const QToolButton *titleLights[3] = {
        m_titleBar ? m_titleBar->findChild<QToolButton *>(QStringLiteral("titleBarClose")) : nullptr,
        m_titleBar ? m_titleBar->findChild<QToolButton *>(QStringLiteral("titleBarMinimize")) : nullptr,
        m_titleBar ? m_titleBar->findChild<QToolButton *>(QStringLiteral("titleBarZoom")) : nullptr,
    };
    bool titleLightsOk = m_titleBar != nullptr;
    for (const QToolButton *light : titleLights) {
        titleLightsOk = titleLightsOk && light
            && light->focusPolicy() == Qt::TabFocus
            && light->testAttribute(Qt::WA_TransparentForMouseEvents)
            && light->width() == 20 && light->height() == 20
            && !light->accessibleName().isEmpty()
            && !light->accessibleDescription().isEmpty();
    }
    const bool timelineA11yOk = m_timeline
        && m_timeline->accessibleName() == QStringLiteral("Timeline")
        && m_timeline->accessibleDescription().contains(QStringLiteral("clips"))
        && m_timeline->accessibleDescription().contains(QStringLiteral("Control plus Alt"));
    bool nudgeActionsOk = m_actNudgeLeft && m_actNudgeRight && m_actMoveTrackUp && m_actMoveTrackDown
        && m_actNudgeLeft->shortcut() == QKeySequence(QStringLiteral("Ctrl+Alt+Left"))
        && m_actNudgeRight->shortcut() == QKeySequence(QStringLiteral("Ctrl+Alt+Right"))
        && m_actMoveTrackUp->shortcut() == QKeySequence(QStringLiteral("Ctrl+Alt+Up"))
        && m_actMoveTrackDown->shortcut() == QKeySequence(QStringLiteral("Ctrl+Alt+Down"));
    const auto menuLetter = [](const QString &text) {
        const int amp = text.indexOf(QLatin1Char('&'));
        return (amp >= 0 && amp + 1 < text.size()) ? text.at(amp + 1).toLower() : QChar();
    };
    bool mnemonicsOk = false;
    QAction *setZoneAction = nullptr;
    for (QAction *menuAction : m_menuBar->actions()) {
        QMenu *menu = menuAction->menu();
        if (!menu) {
            continue;
        }
        for (QAction *action : menu->actions()) {
            if (action->text() == QStringLiteral("Set &Zone from Playhead")) {
                setZoneAction = action;
            }
        }
    }
    if (nudgeActionsOk) {
        QMenu *editMenu = nullptr;
        for (QAction *menuAction : m_menuBar->actions()) {
            QMenu *menu = menuAction->menu();
            if (menu && menu->actions().contains(m_actSplit)) {
                editMenu = menu;
                break;
            }
        }
        nudgeActionsOk = editMenu && editMenu->actions().contains(m_actNudgeLeft)
            && editMenu->actions().contains(m_actNudgeRight)
            && editMenu->actions().contains(m_actMoveTrackUp)
            && editMenu->actions().contains(m_actMoveTrackDown);
        if (nudgeActionsOk) {
            QHash<QChar, int> mnemonicCounts;
            for (QAction *action : editMenu->actions()) {
                const QChar letter = menuLetter(action->text());
                if (!letter.isNull()) {
                    mnemonicCounts[letter] += 1;
                }
            }
            const QAction *moves[] = {
                m_actNudgeLeft, m_actNudgeRight, m_actMoveTrackUp, m_actMoveTrackDown,
            };
            mnemonicsOk = true;
            for (const QAction *action : moves) {
                const QChar letter = menuLetter(action->text());
                mnemonicsOk = mnemonicsOk && !letter.isNull() && mnemonicCounts.value(letter) == 1;
            }
        }
    }
    const bool zoneShortcutOk = setZoneAction && m_actRedo
        && setZoneAction->shortcut() == QKeySequence(QStringLiteral("Ctrl+Shift+."))
        && setZoneAction->shortcut() != m_actRedo->shortcut();
    const bool a11yStaticOk = titleLightsOk && lightContrastOk && darkContrastOk
        && timelineA11yOk && nudgeActionsOk && mnemonicsOk && zoneShortcutOk;
    settingsDlg.setResolution(1280, 720);
    settingsDlg.setFps(30, 1);
    settingsDlg.setProgressive(true);
    settingsDlg.setColorspace(709);
    const QJsonObject newProfile = settingsDlg.profile();
    QString profileError;
    const bool profileApplied = applyProjectProfile(newProfile, &profileError);
    const QJsonObject appliedProfile = m_status.value(QStringLiteral("profile")).toObject();
    const int profileW = appliedProfile.value(QStringLiteral("width")).toInt();
    const int profileH = appliedProfile.value(QStringLiteral("height")).toInt();
    const int profileNum = appliedProfile.value(QStringLiteral("frame_rate")).toObject()
                               .value(QStringLiteral("num")).toInt();
    const int profileDen = appliedProfile.value(QStringLiteral("frame_rate")).toObject()
                               .value(QStringLiteral("den")).toInt();
    const int appliedAspectNum = appliedProfile.value(QStringLiteral("display_aspect_num")).toInt();
    const int appliedAspectDen = appliedProfile.value(QStringLiteral("display_aspect_den")).toInt();
    const int profileRev = m_status.value(QStringLiteral("revision")).toInt();
    undo();
    const QJsonObject revertedProfile = m_status.value(QStringLiteral("profile")).toObject();
    const int originalFpsNum = originalProfile.value(QStringLiteral("frame_rate")).toObject()
                                   .value(QStringLiteral("num")).toInt();
    const int originalFpsDen = originalProfile.value(QStringLiteral("frame_rate")).toObject()
                                   .value(QStringLiteral("den")).toInt();
    const bool profileUndone = revertedProfile.value(QStringLiteral("width")).toInt()
            == originalProfile.value(QStringLiteral("width")).toInt()
        && revertedProfile.value(QStringLiteral("height")).toInt()
            == originalProfile.value(QStringLiteral("height")).toInt()
        && revertedProfile.value(QStringLiteral("frame_rate")).toObject().value(QStringLiteral("num")).toInt()
            == originalFpsNum
        && revertedProfile.value(QStringLiteral("frame_rate")).toObject().value(QStringLiteral("den")).toInt()
            == originalFpsDen;
    m_playhead = 0;
    m_timeline->setPlayhead(0);
    updateStatusBar();

    // ---- Original daily-driver flow -------------------------------------
    const int smokeFrame = 100;
    m_playhead = smokeFrame;
    m_timeline->setPlayhead(smokeFrame);
    selectClipAt(smokeFrame);
    updateStatusBar();
    loadPreview(smokeFrame);

    const QString initialSelection = m_selectedTrack + QStringLiteral("/") + m_selectedClip;
    const int beforeRevision = m_status.value(QStringLiteral("revision")).toInt();
    splitAtPlayhead();
    const int afterSplitRevision = m_status.value(QStringLiteral("revision")).toInt();
    const QString splitSelection = m_selectedClip;
    undo();
    m_playhead = smokeFrame;
    m_timeline->setPlayhead(smokeFrame);
    selectClipAt(smokeFrame);
    updateStatusBar();
    loadPreview(smokeFrame);
    const int afterUndoRevision = m_status.value(QStringLiteral("revision")).toInt();
    const int v1ClipsAfterUndo = m_status.value(QStringLiteral("tracks")).toArray().at(2).toObject()
                                     .value(QStringLiteral("clips")).toArray().size();

    // Drag-move: drag the video clip body from V1 frame 100 up to V2 at the
    // same x. Same-kind track, so the preview follows the cursor and release
    // commits a typed move_clip through the host.
    const QStringList rows = m_timeline->rowTrackIds();
    const int rowV1 = rows.indexOf(QStringLiteral("v1"));
    const int rowV2 = rows.indexOf(QStringLiteral("v2"));
    if (rowV1 < 0 || rowV2 < 0) {
        out << "SMOKE_FAIL timeline rows missing: " << rows.join(',') << "\n";
        QApplication::exit(4);
        return;
    }
    dragMouse(m_timeline, m_timeline->pointForFrame(rowV1, 100),
              m_timeline->pointForFrame(rowV2, 100));
    const int afterMoveRevision = m_status.value(QStringLiteral("revision")).toInt();
    const QString movedTrack = m_selectedTrack;
    const QJsonObject movedClip = m_timeline->selectedClipObject();
    const int movedDuration = movedClip.value(QStringLiteral("duration")).toInt();

    // Edge-trim: drag the right edge of the moved V2 clip from frame 500 back
    // to 400. Release commits trim_clip with the shortened duration.
    dragMouse(m_timeline, m_timeline->pointForFrame(rowV2, 500),
              m_timeline->pointForFrame(rowV2, 400));
    const int afterTrimRevision = m_status.value(QStringLiteral("revision")).toInt();
    const int trimmedDuration = m_timeline->selectedClipObject()
                                    .value(QStringLiteral("duration")).toInt();

    // The two drags are ordinary journal entries: unwinding them returns the
    // clip to V1 with its original 500-frame length.
    undo();
    undo();
    m_playhead = smokeFrame;
    m_timeline->setPlayhead(smokeFrame);
    selectClipAt(smokeFrame);
    updateStatusBar();
    const int afterDragUndoRevision = m_status.value(QStringLiteral("revision")).toInt();
    const int v1ClipsFinal = m_status.value(QStringLiteral("tracks")).toArray().at(2).toObject()
                                 .value(QStringLiteral("clips")).toArray().size();
    const QJsonObject restoredClip = m_timeline->selectedClipObject();
    const int restoredDuration = restoredClip.value(QStringLiteral("duration")).toInt();

    // Pointer jitter below the drag slop stays a click: pressing a clip and
    // moving two pixels must not commit a nudge or add a revision.
    const int slopRevisionBefore = m_status.value(QStringLiteral("revision")).toInt();
    const QPoint slopPress = m_timeline->pointForFrame(rowV1, 120);
    sendMouse(m_timeline, QEvent::MouseButtonPress, slopPress, Qt::LeftButton, Qt::LeftButton);
    sendMouse(m_timeline, QEvent::MouseMove, slopPress + QPoint(2, 0), Qt::NoButton, Qt::LeftButton);
    sendMouse(m_timeline, QEvent::MouseButtonRelease, slopPress + QPoint(2, 0), Qt::LeftButton, Qt::NoButton);
    const QJsonObject slopClip = m_timeline->selectedClipObject();
    const bool dragSlopOk = m_status.value(QStringLiteral("revision")).toInt() == slopRevisionBefore
        && slopClip.value(QStringLiteral("id")).toString() == restoredClip.value(QStringLiteral("id")).toString()
        && slopClip.value(QStringLiteral("start")).toInt() == 0
        && slopClip.value(QStringLiteral("duration")).toInt() == restoredDuration;

    // Ruler drag scrubs live, not only on release; a horizontal wheel or
    // touchpad swipe scrubs the fitted view. Restore the playhead afterwards.
    bool rulerScrubOk = false;
    {
        const int rulerY = 10;
        const int startX = m_timeline->pointForFrame(rowV1, 140).x();
        const int midX = m_timeline->pointForFrame(rowV1, 240).x();
        const int endX = m_timeline->pointForFrame(rowV1, 360).x();
        sendMouse(m_timeline, QEvent::MouseButtonPress, QPoint(startX, rulerY),
                  Qt::LeftButton, Qt::LeftButton);
        const bool pressSeeks = qAbs(m_timeline->playhead() - 140) <= 2;
        sendMouse(m_timeline, QEvent::MouseMove, QPoint(midX, rulerY),
                  Qt::NoButton, Qt::LeftButton);
        const bool liveScrub = qAbs(m_timeline->playhead() - 240) <= 2;
        sendMouse(m_timeline, QEvent::MouseButtonRelease, QPoint(endX, rulerY),
                  Qt::LeftButton, Qt::NoButton);
        const bool releaseSeeks = qAbs(m_timeline->playhead() - 360) <= 2;
        const int beforeWheel = m_timeline->playhead();
        QWheelEvent swipe(QPointF(endX, rulerY),
                          QPointF(m_timeline->mapToGlobal(QPoint(endX, rulerY))),
                          QPoint(), QPoint(-120, 0), Qt::NoButton, Qt::NoModifier,
                          Qt::ScrollUpdate, false);
        QCoreApplication::sendEvent(m_timeline, &swipe);
        const bool wheelScrubs = m_timeline->playhead() > beforeWheel;
        rulerScrubOk = pressSeeks && liveScrub && releaseSeeks && wheelScrubs;
        m_playhead = smokeFrame;
        m_timeline->setPlayhead(smokeFrame);
        onPlayheadChanged(smokeFrame);
        updateStatusBar();
    }

    // Keyboard clip move: nudge the restored V1 clip one frame right and back,
    // prove the left boundary rejects without a revision, then move it up to
    // V2 and back down. The selection follows and the accessible description
    // reports the new start so the move is announced.
    bool nudgeOk = true;
    const QString nudgeClipId = restoredClip.value(QStringLiteral("id")).toString();
    int nudgeRev = m_status.value(QStringLiteral("revision")).toInt();
    m_actNudgeRight->trigger();
    const QJsonObject nudgedRight = m_timeline->selectedClipObject();
    nudgeOk = nudgeOk
        && m_status.value(QStringLiteral("revision")).toInt() == nudgeRev + 1
        && nudgedRight.value(QStringLiteral("id")).toString() == nudgeClipId
        && nudgedRight.value(QStringLiteral("start")).toInt() == 1
        && nudgedRight.value(QStringLiteral("duration")).toInt() == restoredDuration
        && m_timeline->accessibleDescription().contains(QStringLiteral("start frame 1"));
    nudgeRev = m_status.value(QStringLiteral("revision")).toInt();
    m_actNudgeLeft->trigger();
    const QJsonObject nudgedLeft = m_timeline->selectedClipObject();
    nudgeOk = nudgeOk
        && m_status.value(QStringLiteral("revision")).toInt() == nudgeRev + 1
        && nudgedLeft.value(QStringLiteral("start")).toInt() == 0
        && m_timeline->accessibleDescription().contains(QStringLiteral("start frame 0"));
    nudgeRev = m_status.value(QStringLiteral("revision")).toInt();
    m_actNudgeLeft->trigger();
    nudgeOk = nudgeOk
        && m_status.value(QStringLiteral("revision")).toInt() == nudgeRev
        && m_timeline->selectedClipObject().value(QStringLiteral("start")).toInt() == 0
        && statusBar()->currentMessage().contains(QStringLiteral("start of the timeline"));
    nudgeRev = m_status.value(QStringLiteral("revision")).toInt();
    m_actMoveTrackUp->trigger();
    const QJsonObject movedUp = m_timeline->selectedClipObject();
    nudgeOk = nudgeOk
        && m_status.value(QStringLiteral("revision")).toInt() == nudgeRev + 1
        && m_selectedTrack == QStringLiteral("v2")
        && m_timeline->selectedClip() == nudgeClipId
        && movedUp.value(QStringLiteral("id")).toString() == nudgeClipId
        && movedUp.value(QStringLiteral("start")).toInt() == 0;
    nudgeRev = m_status.value(QStringLiteral("revision")).toInt();
    m_actMoveTrackDown->trigger();
    nudgeOk = nudgeOk
        && m_status.value(QStringLiteral("revision")).toInt() == nudgeRev + 1
        && m_selectedTrack == QStringLiteral("v1")
        && m_timeline->selectedClip() == nudgeClipId;
    undo();
    undo();
    undo();
    undo();
    m_playhead = smokeFrame;
    m_timeline->setPlayhead(smokeFrame);
    selectClipAt(smokeFrame);
    updateStatusBar();
    const bool a11yOk = a11yStaticOk && editorFocusOk && nudgeOk;

    // ---- M4: multi-select, box select and batch clip operations ----------
    // Split the restored V1 clip at 250 so two adjacent clips exist
    // (0..250 = c2-2, 250..500 = split id) and exercise the selection gestures
    // against a real timeline.
    m_playhead = 250;
    m_timeline->setPlayhead(250);
    splitAtPlayhead();
    auto clipStartOn = [this](const QString &trackId, const QString &clipId) {
        return findClip(trackId, clipId).value(QStringLiteral("start")).toInt(-1);
    };
    auto ctrlClickAt = [this](const QPoint &pos) {
        sendMouse(m_timeline, QEvent::MouseButtonPress, pos, Qt::LeftButton, Qt::LeftButton,
                  Qt::ControlModifier);
        sendMouse(m_timeline, QEvent::MouseButtonRelease, pos, Qt::LeftButton, Qt::NoButton,
                  Qt::ControlModifier);
    };
    auto shiftClickAt = [this](const QPoint &pos) {
        sendMouse(m_timeline, QEvent::MouseButtonPress, pos, Qt::LeftButton, Qt::LeftButton,
                  Qt::ShiftModifier);
        sendMouse(m_timeline, QEvent::MouseButtonRelease, pos, Qt::LeftButton, Qt::NoButton,
                  Qt::ShiftModifier);
    };
    QString boxLeftId;
    QString boxRightId;
    const QJsonArray boxSplitClips = findTrackObject(m_status, QStringLiteral("v1"))
                                         .value(QStringLiteral("clips")).toArray();
    for (const QJsonValue &value : boxSplitClips) {
        const QJsonObject clip = value.toObject();
        const int start = clip.value(QStringLiteral("start")).toInt();
        if (start == 0) {
            boxLeftId = clip.value(QStringLiteral("id")).toString();
        } else if (start == 250) {
            boxRightId = clip.value(QStringLiteral("id")).toString();
        }
    }
    const bool boxSplitOk = !boxLeftId.isEmpty() && !boxRightId.isEmpty()
        && boxLeftId != boxRightId && boxSplitClips.size() == 2
        && m_timeline->selectedClip() == boxRightId && m_selectedClips.size() == 1;

    // Plain click selects one clip; Ctrl+click toggles a clip in/out of the
    // selection without moving the playhead; Shift+click selects the
    // same-track range from the primary anchor.
    clickMouse(m_timeline, m_timeline->pointForFrame(rowV1, 120));
    const bool singleClickOk = m_timeline->selectedClipCount() == 1
        && m_timeline->selectedClip() == boxLeftId
        && m_selectedTrack == QStringLiteral("v1") && m_selectedClip == boxLeftId
        && m_selectedClips.size() == 1;
    ctrlClickAt(m_timeline->pointForFrame(rowV1, 350));
    const bool ctrlAddOk = m_timeline->selectedClipCount() == 2
        && m_timeline->isClipSelected(QStringLiteral("v1"), boxLeftId)
        && m_timeline->isClipSelected(QStringLiteral("v1"), boxRightId)
        && m_timeline->selectedClip() == boxRightId
        && m_selectedClips.size() == 2
        && m_lblSelection->text().contains(QStringLiteral("2 clips selected"));
    ctrlClickAt(m_timeline->pointForFrame(rowV1, 350));
    const bool ctrlRemoveOk = m_timeline->selectedClipCount() == 1
        && m_timeline->isClipSelected(QStringLiteral("v1"), boxLeftId)
        && m_timeline->selectedClip() == boxLeftId && m_selectedClips.size() == 1;
    shiftClickAt(m_timeline->pointForFrame(rowV1, 350));
    const bool shiftRangeOk = m_timeline->selectedClipCount() == 2
        && m_timeline->isClipSelected(QStringLiteral("v1"), boxLeftId)
        && m_timeline->isClipSelected(QStringLiteral("v1"), boxRightId)
        && m_timeline->selectedClip() == boxLeftId
        && m_selectedClips.size() == 2;

    // A plain click on empty space clears the selection and seeks; dragging
    // from empty space draws a marquee box; Ctrl+drag adds the hits.
    clickMouse(m_timeline, m_timeline->pointForFrame(rowV2, 400));
    const bool emptyClickOk = m_timeline->selectedClipCount() == 0
        && m_timeline->selectedClip().isEmpty() && m_selectedClip.isEmpty()
        && m_selectedClips.isEmpty() && m_timeline->playhead() == 400;
    dragMouse(m_timeline, m_timeline->pointForFrame(rowV2, 40),
              m_timeline->pointForFrame(rowV1, 480));
    const bool boxSelectOk = m_timeline->selectedClipCount() == 2
        && m_timeline->isClipSelected(QStringLiteral("v1"), boxLeftId)
        && m_timeline->isClipSelected(QStringLiteral("v1"), boxRightId)
        && m_timeline->selectedClip() == boxLeftId
        && m_selectedClips.size() == 2 && m_timeline->playhead() == 400;
    dragMouse(m_timeline, m_timeline->pointForFrame(rowV2, 40),
              m_timeline->pointForFrame(rowV1, 200));
    const bool boxLeftOnlyOk = m_timeline->selectedClipCount() == 1
        && m_timeline->selectedClip() == boxLeftId && m_selectedClips.size() == 1;
    dragMouse(m_timeline, m_timeline->pointForFrame(rowV2, 300),
              m_timeline->pointForFrame(rowV1, 480), Qt::ControlModifier);
    const bool boxAddOk = m_timeline->selectedClipCount() == 2
        && m_timeline->isClipSelected(QStringLiteral("v1"), boxLeftId)
        && m_timeline->isClipSelected(QStringLiteral("v1"), boxRightId)
        && m_timeline->selectedClip() == boxLeftId && m_selectedClips.size() == 2;

    // Dragging one clip of the selection moves the whole group by the same
    // offset in one atomic move_clips transaction (one revision, one undo
    // step), and the moved clips stay selected.
    const int groupMoveRevBefore = m_status.value(QStringLiteral("revision")).toInt();
    dragMouse(m_timeline, m_timeline->pointForFrame(rowV1, 120),
              m_timeline->pointForFrame(rowV1, 170));
    const int groupMoveRevAfter = m_status.value(QStringLiteral("revision")).toInt();
    const bool groupMoveOk = clipStartOn(QStringLiteral("v1"), boxLeftId) == 50
        && clipStartOn(QStringLiteral("v1"), boxRightId) == 300
        && groupMoveRevAfter == groupMoveRevBefore + 1
        && m_timeline->selectedClipCount() == 2
        && m_selectedClips.size() == 2
        && m_timeline->isClipSelected(QStringLiteral("v1"), boxLeftId)
        && m_timeline->isClipSelected(QStringLiteral("v1"), boxRightId);
    undo();
    const bool groupMoveUndoOk = clipStartOn(QStringLiteral("v1"), boxLeftId) == 0
        && clipStartOn(QStringLiteral("v1"), boxRightId) == 250
        && m_status.value(QStringLiteral("revision")).toInt() == groupMoveRevBefore + 2;
    // Re-select the group from scratch (the undo keeps it, but make the next
    // assertions independent of that).
    clickMouse(m_timeline, m_timeline->pointForFrame(rowV1, 120));
    shiftClickAt(m_timeline->pointForFrame(rowV1, 350));
    const bool reselectOk = m_timeline->selectedClipCount() == 2 && m_selectedClips.size() == 2;

    // Batch lift: one transaction, two lift_clip operations; undo restores both.
    const int batchLiftRevBefore = m_status.value(QStringLiteral("revision")).toInt();
    liftSelection();
    const bool batchLiftOk = m_status.value(QStringLiteral("revision")).toInt() == batchLiftRevBefore + 1
        && findTrackObject(m_status, QStringLiteral("v1")).value(QStringLiteral("clips")).toArray().isEmpty()
        && m_selectedClips.isEmpty() && m_timeline->selectedClipCount() == 0;
    undo();
    const bool batchLiftUndoOk = clipStartOn(QStringLiteral("v1"), boxLeftId) == 0
        && clipStartOn(QStringLiteral("v1"), boxRightId) == 250
        && findTrackObject(m_status, QStringLiteral("v1")).value(QStringLiteral("clips")).toArray().size() == 2;

    // Batch extract: one transaction, two extract_clip operations (gap
    // closed); undo restores both clips at their original starts.
    clickMouse(m_timeline, m_timeline->pointForFrame(rowV1, 120));
    shiftClickAt(m_timeline->pointForFrame(rowV1, 350));
    const int batchExtractRevBefore = m_status.value(QStringLiteral("revision")).toInt();
    extractSelection();
    const bool batchExtractOk = m_status.value(QStringLiteral("revision")).toInt() == batchExtractRevBefore + 1
        && findTrackObject(m_status, QStringLiteral("v1")).value(QStringLiteral("clips")).toArray().isEmpty()
        && m_selectedClips.isEmpty() && m_timeline->selectedClipCount() == 0;
    undo();
    const bool batchExtractUndoOk = clipStartOn(QStringLiteral("v1"), boxLeftId) == 0
        && clipStartOn(QStringLiteral("v1"), boxRightId) == 250
        && findTrackObject(m_status, QStringLiteral("v1")).value(QStringLiteral("clips")).toArray().size() == 2;

    // Batch duplicate: copies of both clips land after the selected range
    // (500 and 750) in one transaction; the copies become the selection; undo
    // removes both copies at once.
    clickMouse(m_timeline, m_timeline->pointForFrame(rowV1, 120));
    shiftClickAt(m_timeline->pointForFrame(rowV1, 350));
    const int batchDupRevBefore = m_status.value(QStringLiteral("revision")).toInt();
    duplicateSelection();
    const QJsonArray dupClips = findTrackObject(m_status, QStringLiteral("v1"))
                                    .value(QStringLiteral("clips")).toArray();
    QJsonObject dupLeft;
    QJsonObject dupRight;
    for (const QJsonValue &value : dupClips) {
        const QJsonObject clip = value.toObject();
        const int start = clip.value(QStringLiteral("start")).toInt();
        if (start == 500) {
            dupLeft = clip;
        } else if (start == 750) {
            dupRight = clip;
        }
    }
    const QString dupLeftId = dupLeft.value(QStringLiteral("id")).toString();
    const QString dupRightId = dupRight.value(QStringLiteral("id")).toString();
    const bool batchDupOk = m_status.value(QStringLiteral("revision")).toInt() == batchDupRevBefore + 1
        && dupClips.size() == 4 && !dupLeftId.isEmpty() && !dupRightId.isEmpty()
        && dupLeftId != boxLeftId && dupRightId != boxRightId && dupLeftId != dupRightId
        && dupLeft.value(QStringLiteral("duration")).toInt() == 250
        && dupRight.value(QStringLiteral("duration")).toInt() == 250
        && m_timeline->selectedClipCount() == 2 && m_selectedClips.size() == 2
        && m_timeline->isClipSelected(QStringLiteral("v1"), dupLeftId)
        && m_timeline->isClipSelected(QStringLiteral("v1"), dupRightId)
        && m_timeline->selectedClip() == dupLeftId;
    undo();
    const bool batchDupUndoOk = findTrackObject(m_status, QStringLiteral("v1"))
                                    .value(QStringLiteral("clips")).toArray().size() == 2
        && clipStartOn(QStringLiteral("v1"), boxLeftId) == 0
        && clipStartOn(QStringLiteral("v1"), boxRightId) == 250
        && m_status.value(QStringLiteral("revision")).toInt() == batchDupRevBefore + 2;

    // Unwind the setup split so the following smoke sections see the original
    // single 500-frame V1 clip again.
    undo();
    const bool boxCleanupOk = findTrackObject(m_status, QStringLiteral("v1"))
                                  .value(QStringLiteral("clips")).toArray().size() == 1
        && clipStartOn(QStringLiteral("v1"), QStringLiteral("c2-2")) == 0;
    selectClipAt(smokeFrame);
    updateStatusBar();
    m_playhead = smokeFrame;
    m_timeline->setPlayhead(smokeFrame);

    // ---- M5: track header drag-reorder -----------------------------------
    auto modelTrackOrder = [this]() {
        QStringList ids;
        for (const QJsonValue &value : m_status.value(QStringLiteral("tracks")).toArray()) {
            ids.append(value.toObject().value(QStringLiteral("id")).toString());
        }
        return ids;
    };
    const QStringList trackOrderInitial = m_timeline->rowTrackIds();
    const QStringList modelOrderInitial = modelTrackOrder();
    // Clicking a header body (not a chip) activates the track without editing.
    const int trackClickRevBefore = m_status.value(QStringLiteral("revision")).toInt();
    const int trackClickRow = m_timeline->rowTrackIds().indexOf(QStringLiteral("a1"));
    clickMouse(m_timeline, m_timeline->headerCenterPoint(trackClickRow));
    const bool trackClickOk = m_timeline->activeTrack() == QStringLiteral("a1")
        && m_status.value(QStringLiteral("revision")).toInt() == trackClickRevBefore
        && m_timeline->rowTrackIds() == trackOrderInitial;

    // Drag the v2 header onto the v1 row: display becomes [v1, v2, a2, a1]
    // and the model track list [a1, a2, v2, v1] in one transaction; undo
    // restores both orders.
    const QStringList videoDisplayExpected{QStringLiteral("v1"), QStringLiteral("v2"),
                                           QStringLiteral("a2"), QStringLiteral("a1")};
    const QStringList videoModelExpected{QStringLiteral("a1"), QStringLiteral("a2"),
                                         QStringLiteral("v2"), QStringLiteral("v1")};
    const int trackReorderRevBefore = m_status.value(QStringLiteral("revision")).toInt();
    const int dragV2Row = m_timeline->rowTrackIds().indexOf(QStringLiteral("v2"));
    const int dragV1Row = m_timeline->rowTrackIds().indexOf(QStringLiteral("v1"));
    dragMouse(m_timeline, m_timeline->headerCenterPoint(dragV2Row),
              m_timeline->headerCenterPoint(dragV1Row));
    const bool trackReorderOk = m_timeline->rowTrackIds() == videoDisplayExpected
        && modelTrackOrder() == videoModelExpected
        && m_status.value(QStringLiteral("revision")).toInt() == trackReorderRevBefore + 1;
    undo();
    const bool trackReorderUndoOk = m_timeline->rowTrackIds() == trackOrderInitial
        && modelTrackOrder() == modelOrderInitial
        && m_status.value(QStringLiteral("revision")).toInt() == trackReorderRevBefore + 2;

    // Drag the a2 header onto the a1 row: display becomes [v2, v1, a1, a2]
    // and the model track list [a2, a1, v1, v2]; undo restores both.
    const QStringList audioDisplayExpected{QStringLiteral("v2"), QStringLiteral("v1"),
                                           QStringLiteral("a1"), QStringLiteral("a2")};
    const QStringList audioModelExpected{QStringLiteral("a2"), QStringLiteral("a1"),
                                         QStringLiteral("v1"), QStringLiteral("v2")};
    const int trackAudioRevBefore = m_status.value(QStringLiteral("revision")).toInt();
    const int dragA2Row = m_timeline->rowTrackIds().indexOf(QStringLiteral("a2"));
    const int dragA1Row = m_timeline->rowTrackIds().indexOf(QStringLiteral("a1"));
    dragMouse(m_timeline, m_timeline->headerCenterPoint(dragA2Row),
              m_timeline->headerCenterPoint(dragA1Row));
    const bool trackAudioReorderOk = m_timeline->rowTrackIds() == audioDisplayExpected
        && modelTrackOrder() == audioModelExpected
        && m_status.value(QStringLiteral("revision")).toInt() == trackAudioRevBefore + 1;
    undo();
    const bool trackAudioReorderUndoOk = m_timeline->rowTrackIds() == trackOrderInitial
        && modelTrackOrder() == modelOrderInitial
        && m_status.value(QStringLiteral("revision")).toInt() == trackAudioRevBefore + 2;

    // Cross-kind drops clamp to the dragged track's kind, so dragging the
    // bottom video onto audio (or the top audio onto video) changes nothing
    // and commits no transaction.
    const int trackClampRevBefore = m_status.value(QStringLiteral("revision")).toInt();
    const int clampRowV1 = m_timeline->rowTrackIds().indexOf(QStringLiteral("v1"));
    const int clampRowA2 = m_timeline->rowTrackIds().indexOf(QStringLiteral("a2"));
    dragMouse(m_timeline, m_timeline->headerCenterPoint(clampRowV1),
              m_timeline->headerCenterPoint(clampRowA2));
    const bool videoClampOk = m_status.value(QStringLiteral("revision")).toInt() == trackClampRevBefore
        && m_timeline->rowTrackIds() == trackOrderInitial;
    dragMouse(m_timeline, m_timeline->headerCenterPoint(clampRowA2),
              m_timeline->headerCenterPoint(clampRowV1));
    const bool audioClampOk = m_status.value(QStringLiteral("revision")).toInt() == trackClampRevBefore
        && m_timeline->rowTrackIds() == trackOrderInitial;
    const bool trackClampOk = videoClampOk && audioClampOk;
    const bool trackReorderCleanupOk = m_timeline->rowTrackIds() == trackOrderInitial
        && modelTrackOrder() == modelOrderInitial
        && m_status.value(QStringLiteral("revision")).toInt() == trackClampRevBefore;
    // Audio track reorders rebuild the mixer rows with deleteLater(); flush
    // those old rows so later smoke lookups only find the live widgets.
    QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
    selectClipAt(smokeFrame);
    updateStatusBar();
    m_playhead = smokeFrame;
    m_timeline->setPlayhead(smokeFrame);

    // ---- Zoom view, snapping, track header chips, zone -------------------
    const int snapPoints = m_status.value(QStringLiteral("snap_points")).toArray().size();
    zoomIn();
    const bool zoomed = m_timeline->isZoomed();
    zoomFit();
    const bool fit = !m_timeline->isZoomed();

    // Snapping: the V1 clip spans 0..500. Drag it right so its raw start lands
    // on frame 74; the zone end at frame 76 is within the snap tolerance, so
    // release commits start 76.
    dragMouse(m_timeline, m_timeline->pointForFrame(rowV1, 100),
              m_timeline->pointForFrame(rowV1, 174));
    const int snapStart = m_timeline->selectedClipObject().value(QStringLiteral("start")).toInt();
    undo();
    m_playhead = smokeFrame;
    m_timeline->setPlayhead(smokeFrame);
    selectClipAt(smokeFrame);
    updateStatusBar();
    const int snapAfterUndoStart = m_timeline->selectedClipObject().value(QStringLiteral("start")).toInt();

    // Track header Mute chip on A1 (real click on the header chip).
    const int rowA1 = m_timeline->rowTrackIds().indexOf(QStringLiteral("a1"));
    clickMouse(m_timeline, m_timeline->headerChipPoint(rowA1, 0));
    const bool a1Muted = findTrackObject(m_status, QStringLiteral("a1")).value(QStringLiteral("muted")).toBool();
    undo();
    const bool a1MutedAfterUndo = findTrackObject(m_status, QStringLiteral("a1")).value(QStringLiteral("muted")).toBool();

    // Zone from playhead, and the render dialog's zone range.
    m_playhead = smokeFrame;
    m_timeline->setPlayhead(smokeFrame);
    setZoneAtPlayhead();
    const QJsonObject zone = m_status.value(QStringLiteral("zone")).toObject();
    const int zoneStart = zone.value(QStringLiteral("start")).toInt(-1);
    const int zoneFrames = zone.value(QStringLiteral("duration")).toInt(-1);
    RenderDialog zoneDlg(QStringLiteral("zone.mp4"), duration, true, zoneStart, zoneFrames, m_playhead, this);
    zoneDlg.setRangeIndex(1);
    const QJsonObject zoneParams = zoneDlg.params();
    const int zoneRangeStart = zoneParams.value(QStringLiteral("start")).toInt();
    const int zoneRangeFrames = zoneParams.value(QStringLiteral("frames")).toInt();
    clearZone();
    const bool zoneCleared = m_status.value(QStringLiteral("zone")).isNull();

    // ---- Bin insert / overwrite on the empty V2 track --------------------
    m_timeline->setActiveTrack(QStringLiteral("v2"));
    m_playhead = 0;
    m_timeline->setPlayhead(0);
    updateStatusBar();
    if (m_bin->count() > 0) {
        m_bin->setCurrentRow(0);
    }
    const QString binSource = selectedSourceId();
    overwriteFromBin();
    QJsonObject v2Track = findTrackObject(m_status, QStringLiteral("v2"));
    QJsonArray v2Clips = v2Track.value(QStringLiteral("clips")).toArray();
    const int overwriteClips = v2Clips.size();
    const int overwriteDuration = v2Clips.isEmpty() ? -1 : v2Clips.at(0).toObject().value(QStringLiteral("duration")).toInt();
    insertFromBin();
    v2Track = findTrackObject(m_status, QStringLiteral("v2"));
    v2Clips = v2Track.value(QStringLiteral("clips")).toArray();
    const int insertClips = v2Clips.size();
    const int insertShift = insertClips >= 2 ? v2Clips.at(1).toObject().value(QStringLiteral("start")).toInt() : -1;

    // Alt+drag the right edge of the first V2 clip from frame 150 back to 100:
    // ripple trim shortens it to 100 frames and pulls the second clip (which
    // started at 150) left to frame 100.
    dragMouse(m_timeline, m_timeline->pointForFrame(rowV2, 150),
              m_timeline->pointForFrame(rowV2, 100), Qt::AltModifier);
    v2Track = findTrackObject(m_status, QStringLiteral("v2"));
    v2Clips = v2Track.value(QStringLiteral("clips")).toArray();
    const int rippleDuration = v2Clips.isEmpty()
        ? -1 : v2Clips.at(0).toObject().value(QStringLiteral("duration")).toInt();
    const int rippleShift = v2Clips.size() >= 2
        ? v2Clips.at(1).toObject().value(QStringLiteral("start")).toInt() : -1;
    undo();
    undo();
    undo();
    const int v2ClipsAfterUndo = findTrackObject(m_status, QStringLiteral("v2"))
                                     .value(QStringLiteral("clips")).toArray().size();
    m_playhead = smokeFrame;
    m_timeline->setPlayhead(smokeFrame);
    selectClipAt(smokeFrame);
    updateStatusBar();

    // ---- Effect stack: dialog validation, add, edit ----------------------
    EffectDialog badDlg(QStringLiteral("probe"), QJsonObject(), false, this);
    badDlg.setService(QString());
    const bool badRejected = !badDlg.validate().isEmpty();
    EffectDialog graphDlg(QStringLiteral("probe"), QJsonObject(), false, this);
    graphDlg.setService(QStringLiteral("volume"));
    graphDlg.setParamsText(QStringLiteral("gain=3\ntext=demo\nflag=true"));
    const QJsonObject graphParams = graphDlg.params();
    const bool dialogOk = badRejected && graphDlg.validate().isEmpty()
        && graphParams.value(QStringLiteral("gain")).toDouble() == 3.0
        && graphParams.value(QStringLiteral("text")).toString() == QStringLiteral("demo")
        && graphParams.value(QStringLiteral("flag")).toBool() == true;

    applyAddEffect(QStringLiteral("v1"), QStringLiteral("c2-2"), QStringLiteral("brightness"),
                   QJsonObject{{QStringLiteral("level"), 1.5}}, false);
    QJsonObject clipFx = findClipObject(m_status, QStringLiteral("v1"), QStringLiteral("c2-2"));
    QJsonArray fxList = clipFx.value(QStringLiteral("effects")).toArray();
    const int effectCount = fxList.size();
    const QJsonObject addedFx = fxList.isEmpty() ? QJsonObject() : fxList.at(0).toObject();
    const QString effectService = addedFx.value(QStringLiteral("service")).toString();
    const QString effectId = addedFx.value(QStringLiteral("id")).toString();
    const double effectLevel = addedFx.value(QStringLiteral("params")).toObject()
                                   .value(QStringLiteral("level")).toDouble();
    applyUpdateEffect(QStringLiteral("v1"), QStringLiteral("c2-2"), 0,
                      QJsonObject{{QStringLiteral("level"), 2.0}}, true);
    clipFx = findClipObject(m_status, QStringLiteral("v1"), QStringLiteral("c2-2"));
    fxList = clipFx.value(QStringLiteral("effects")).toArray();
    const QJsonObject editedFx = fxList.isEmpty() ? QJsonObject() : fxList.at(0).toObject();
    const bool effectDisabled = editedFx.value(QStringLiteral("disabled")).toBool();
    const double effectLevelEdit = editedFx.value(QStringLiteral("params")).toObject()
                                       .value(QStringLiteral("level")).toDouble();

    // Keyframe authoring through the effect dialog: animated parameter name +
    // `frame[marker]=value` entries become typed keyframes on the effect.
    EffectDialog kfDlg(QStringLiteral("clip c2-2 on v1"), QJsonObject(), false, this);
    kfDlg.setService(QStringLiteral("brightness"));
    kfDlg.setParamsText(QString());
    kfDlg.setKeyframeParamText(QStringLiteral("level"));
    kfDlg.setKeyframesText(QStringLiteral("0=1.0; 24~=2.5"));
    const QJsonArray kfParsed = kfDlg.keyframes();
    const bool kfDialogOk = kfDlg.validate().isEmpty()
        && kfDlg.keyframeParam() == QStringLiteral("level") && kfParsed.size() == 2
        && kfParsed.at(1).toObject().value(QStringLiteral("frame")).toInt() == 24
        && kfParsed.at(1).toObject().value(QStringLiteral("interpolation")).toString()
               == QStringLiteral("smooth");
    EffectDialog kfBadDlg(QStringLiteral("clip c2-2 on v1"), QJsonObject(), false, this);
    kfBadDlg.setService(QStringLiteral("brightness"));
    kfBadDlg.setParamsText(QString());
    kfBadDlg.setKeyframeParamText(QStringLiteral("level"));
    kfBadDlg.setKeyframesText(QStringLiteral("24=1; 0=2"));
    const bool kfDialogRejectsOrder = !kfBadDlg.validate().isEmpty();
    EffectDialog kfClashDlg(QStringLiteral("clip c2-2 on v1"), QJsonObject(), false, this);
    kfClashDlg.setService(QStringLiteral("brightness"));
    kfClashDlg.setParamsText(QStringLiteral("level=1.5"));
    kfClashDlg.setKeyframeParamText(QStringLiteral("level"));
    kfClashDlg.setKeyframesText(QStringLiteral("0=1.0; 24=2.0"));
    const bool kfDialogRejectsClash = !kfClashDlg.validate().isEmpty();
    applyUpdateEffect(QStringLiteral("v1"), QStringLiteral("c2-2"), 0, QJsonObject(), true,
                      kfDlg.keyframeParam(), kfDlg.keyframes());
    clipFx = findClipObject(m_status, QStringLiteral("v1"), QStringLiteral("c2-2"));
    fxList = clipFx.value(QStringLiteral("effects")).toArray();
    const QJsonObject kfFx = fxList.isEmpty() ? QJsonObject() : fxList.at(0).toObject();
    const QString kfEffectParam = kfFx.value(QStringLiteral("keyframe_param")).toString();
    const QJsonArray kfEffectList = kfFx.value(QStringLiteral("keyframes")).toArray();
    const int kfEffectCount = kfEffectList.size();
    const QString kfEffectInterp = kfEffectCount > 1
        ? kfEffectList.at(1).toObject().value(QStringLiteral("interpolation")).toString()
        : QString();
    const bool kfDialogCombinedOk = kfDialogOk && kfDialogRejectsOrder && kfDialogRejectsClash
        && kfEffectParam == QStringLiteral("level") && kfEffectCount == 2
        && kfEffectInterp == QStringLiteral("smooth")
        && !kfFx.value(QStringLiteral("params")).toObject().contains(QStringLiteral("level"));

    // ---- Slice 9: transitions (compositions) inspector + dialogs ----------
    auto transitionById = [this](const QString &id) -> QJsonObject {
        for (const QJsonValue &value : m_status.value(QStringLiteral("transitions")).toArray()) {
            const QJsonObject transition = value.toObject();
            if (transition.value(QStringLiteral("id")).toString() == id) {
                return transition;
            }
        }
        return QJsonObject();
    };
    const QJsonArray allTracks = m_status.value(QStringLiteral("tracks")).toArray();
    TransitionDialog trAddDlg(QJsonObject(), allTracks, false, QStringLiteral("v2"), this);
    const bool trDefaultsOk = trAddDlg.service().isEmpty()
        && trAddDlg.fromTrack() == QStringLiteral("v1")
        && trAddDlg.toTrack() == QStringLiteral("v2");
    trAddDlg.setService(QStringLiteral("luma"));
    trAddDlg.setFromTrack(QStringLiteral("v1"));
    trAddDlg.setToTrack(QStringLiteral("v2"));
    trAddDlg.setParamsText(QStringLiteral("kdenlive_id=dissolve\nalpha_over=1"));
    const QJsonObject trAddParams = trAddDlg.params();
    const bool trAddDialogOk = trDefaultsOk && trAddDlg.validate().isEmpty()
        && trAddDlg.service() == QStringLiteral("luma")
        && trAddDlg.fromTrack() == QStringLiteral("v1")
        && trAddDlg.toTrack() == QStringLiteral("v2")
        && trAddDlg.params().value(QStringLiteral("kdenlive_id")).toString()
               == QStringLiteral("dissolve")
        && trAddParams.value(QStringLiteral("alpha_over")).toDouble() == 1.0
        && !trAddDlg.disabled();
    TransitionDialog trBadSvcDlg(QJsonObject(), allTracks, false, QStringLiteral("v2"), this);
    const bool trRejectsEmpty = !trBadSvcDlg.validate().isEmpty();
    TransitionDialog trBadParamDlg(QJsonObject(), allTracks, false, QStringLiteral("v2"), this);
    trBadParamDlg.setService(QStringLiteral("mix"));
    trBadParamDlg.setParamsText(QStringLiteral("mlt_service=luma"));
    const bool trRejectsManaged = !trBadParamDlg.validate().isEmpty();
    TransitionDialog trDupParamDlg(QJsonObject(), allTracks, false, QStringLiteral("v2"), this);
    trDupParamDlg.setService(QStringLiteral("mix"));
    trDupParamDlg.setParamsText(QStringLiteral("sum=1\nsum=2"));
    const bool trRejectsDuplicate = !trDupParamDlg.validate().isEmpty();
    const bool trDialogCombinedOk = trAddDialogOk && trRejectsEmpty && trRejectsManaged
        && trRejectsDuplicate;
    const bool trAdded = applyAddTransition(trAddDlg.service(), trAddDlg.fromTrack(),
                                            trAddDlg.toTrack(), trAddParams, trAddDlg.disabled(),
                                            QStringLiteral("tr-1"));
    const QJsonObject trAfterAdd = transitionById(QStringLiteral("tr-1"));
    const QString trAddService = trAfterAdd.value(QStringLiteral("service")).toString();
    const QString trAddFrom = trAfterAdd.value(QStringLiteral("from_track")).toString();
    const QString trAddTo = trAfterAdd.value(QStringLiteral("to_track")).toString();
    const bool trAddOk = trAdded && trAddService == QStringLiteral("luma")
        && trAddFrom == QStringLiteral("v1") && trAddTo == QStringLiteral("v2")
        && trAfterAdd.value(QStringLiteral("params")).toObject()
               .value(QStringLiteral("kdenlive_id")).toString() == QStringLiteral("dissolve")
        && trAfterAdd.value(QStringLiteral("params")).toObject()
               .value(QStringLiteral("alpha_over")).toDouble() == 1.0
        && !trAfterAdd.value(QStringLiteral("disabled")).toBool();

    TransitionDialog trEditDlg(trAfterAdd, allTracks, true, QString(), this);
    const bool trPrefillOk = trEditDlg.service() == QStringLiteral("luma")
        && trEditDlg.fromTrack() == QStringLiteral("v1")
        && trEditDlg.toTrack() == QStringLiteral("v2")
        && trEditDlg.params().value(QStringLiteral("kdenlive_id")).toString()
               == QStringLiteral("dissolve")
        && trEditDlg.validate().isEmpty();
    trEditDlg.setService(QStringLiteral("mix"));
    trEditDlg.setFromTrack(QString());
    trEditDlg.setToTrack(QStringLiteral("v1"));
    trEditDlg.setParamsText(QStringLiteral("always_active=1\nsum=1"));
    trEditDlg.setDisabled(true);
    const bool trUpdated = applyUpdateTransition(QStringLiteral("tr-1"), trEditDlg.service(),
                                                 trEditDlg.fromTrack(), trEditDlg.toTrack(),
                                                 trEditDlg.params(), trEditDlg.disabled());
    const QJsonObject trAfterUpdate = transitionById(QStringLiteral("tr-1"));
    const int trUpdatedRevision = m_status.value(QStringLiteral("revision")).toInt();
    const QString trUpdateService = trAfterUpdate.value(QStringLiteral("service")).toString();
    const QString trUpdateFrom = trAfterUpdate.value(QStringLiteral("from_track")).toString();
    const bool trUpdateDisabled = trAfterUpdate.value(QStringLiteral("disabled")).toBool();
    const bool trUpdateOk = trUpdated && trPrefillOk
        && trAfterUpdate.value(QStringLiteral("id")).toString() == QStringLiteral("tr-1")
        && trUpdateService == QStringLiteral("mix")
        && trAfterUpdate.value(QStringLiteral("from_track")).isNull()
        && trAfterUpdate.value(QStringLiteral("to_track")).toString() == QStringLiteral("v1")
        && trAfterUpdate.value(QStringLiteral("params")).toObject()
               .value(QStringLiteral("always_active")).toDouble() == 1.0
        && trAfterUpdate.value(QStringLiteral("params")).toObject()
               .value(QStringLiteral("sum")).toDouble() == 1.0
        && !trAfterUpdate.value(QStringLiteral("params")).toObject().contains(QStringLiteral("softness"))
        && !trAfterUpdate.value(QStringLiteral("params")).toObject().contains(QStringLiteral("kdenlive_id"))
        && trUpdateDisabled;

    const bool trRemoved = applyRemoveTransition(QStringLiteral("tr-1"));
    const int trAfterRemoveCount = m_status.value(QStringLiteral("transitions")).toArray().size();
    undo();
    const QJsonObject trAfterUndoUpdate = transitionById(QStringLiteral("tr-1"));
    const bool trUndoUpdateOk = trUpdatedRevision > 0
        && trAfterUndoUpdate.value(QStringLiteral("service")).toString() == QStringLiteral("mix")
        && trAfterUndoUpdate.value(QStringLiteral("from_track")).isNull()
        && trAfterUndoUpdate.value(QStringLiteral("disabled")).toBool();
    undo();
    const QJsonObject trAfterUndoAdd = transitionById(QStringLiteral("tr-1"));
    const bool trUndoAddOk = trAfterUndoAdd.value(QStringLiteral("service")).toString()
            == QStringLiteral("luma")
        && trAfterUndoAdd.value(QStringLiteral("from_track")).toString() == QStringLiteral("v1")
        && trAfterUndoAdd.value(QStringLiteral("to_track")).toString() == QStringLiteral("v2")
        && trAfterUndoAdd.value(QStringLiteral("params")).toObject()
               .value(QStringLiteral("kdenlive_id")).toString() == QStringLiteral("dissolve");
    undo();
    const bool trUndoRemoveOk = m_status.value(QStringLiteral("transitions")).toArray().isEmpty();
    const bool trAllOk = trDialogCombinedOk && trAddOk && trUpdateOk && trRemoved
        && trAfterRemoveCount == 0 && trUndoUpdateOk && trUndoAddOk && trUndoRemoveOk;

    // ---- Slice 9: audio mixer (fader/pan/mute via typed ops + tab) --------
    const bool mixSet = applySetTrackMix(QStringLiteral("a1"), -6.0, 0.5);
    const QJsonObject mixAfterSet = m_status.value(QStringLiteral("track_mix")).toObject()
                                        .value(QStringLiteral("a1")).toObject();
    auto *mixGainBox = m_mixerHost
        ? m_mixerHost->findChild<QDoubleSpinBox *>(QStringLiteral("mixGain_a1"))
        : nullptr;
    auto *mixPanBox = m_mixerHost
        ? m_mixerHost->findChild<QDoubleSpinBox *>(QStringLiteral("mixPan_a1"))
        : nullptr;
    auto *mixMuteBox = m_mixerHost
        ? m_mixerHost->findChild<QCheckBox *>(QStringLiteral("mixMute_a1"))
        : nullptr;
    const bool mixWidgetsOk = mixGainBox && mixPanBox && mixMuteBox
        && qFuzzyCompare(mixGainBox->value() + 1.0, -6.0 + 1.0)
        && qFuzzyCompare(mixPanBox->value() + 1.0, 0.5 + 1.0)
        && !mixMuteBox->isChecked();
    const bool mixReject = !applySetTrackMix(QStringLiteral("v1"), -3.0, 0.0);
    const bool mixMuteSet = applySetTrackMute(QStringLiteral("a1"), true);
    const bool mixMuted = findTrackObject(m_status, QStringLiteral("a1"))
                              .value(QStringLiteral("muted"))
                              .toBool();
    const bool mixMutedWidget = mixMuteBox && mixMuteBox->isChecked();
    undo();
    const bool mixUnmuted = !findTrackObject(m_status, QStringLiteral("a1"))
                                 .value(QStringLiteral("muted"))
                                 .toBool();
    const bool mixSetKept = !m_status.value(QStringLiteral("track_mix")).toObject().isEmpty();
    undo();
    const bool mixCleared = m_status.value(QStringLiteral("track_mix")).toObject().isEmpty();
    const bool mixAllOk = mixSet && mixAfterSet.value(QStringLiteral("gain_db")).toDouble() == -6.0
        && mixAfterSet.value(QStringLiteral("pan")).toDouble() == 0.5 && mixWidgetsOk && mixReject
        && mixMuteSet && mixMuted && mixMutedWidget && mixUnmuted && mixSetKept && mixCleared;

    // ---- Slice 9: clip speed (typed op -> MLT timewarp producer + Clip tab)
    QString speedTrackId;
    QString speedClipId;
    int speedClipBefore = 0;
    double speedBefore = 1.0;
    for (const QJsonValue &trackValue : m_status.value(QStringLiteral("tracks")).toArray()) {
        const QJsonObject trackObj = trackValue.toObject();
        if (trackObj.value(QStringLiteral("kind")).toString() != QStringLiteral("video")) {
            continue;
        }
        for (const QJsonValue &clipValue : trackObj.value(QStringLiteral("clips")).toArray()) {
            const QJsonObject clipObj = clipValue.toObject();
            if (clipObj.value(QStringLiteral("source_id")).isString()
                && clipObj.value(QStringLiteral("duration")).toInt() >= 2) {
                speedTrackId = trackObj.value(QStringLiteral("id")).toString();
                speedClipId = clipObj.value(QStringLiteral("id")).toString();
                speedClipBefore = clipObj.value(QStringLiteral("duration")).toInt();
                speedBefore = clipObj.value(QStringLiteral("speed")).toDouble(1.0);
                break;
            }
        }
        if (!speedClipId.isEmpty()) {
            break;
        }
    }
    if (!speedClipId.isEmpty()) {
        onClipSelected(speedTrackId, speedClipId);
    }
    const bool speedApply = !speedClipId.isEmpty()
        && applySetClipSpeed(speedTrackId, speedClipId, 2.0);
    const QJsonObject speedClipAfter = speedApply ? findClip(speedTrackId, speedClipId) : QJsonObject();
    const int speedExpectedAfter = qRound(double(speedClipBefore) * speedBefore / 2.0);
    const bool speedSetOk = speedApply
        && qFuzzyCompare(speedClipAfter.value(QStringLiteral("speed")).toDouble(), 2.0)
        && speedClipAfter.value(QStringLiteral("duration")).toInt() == speedExpectedAfter;
    const bool speedWidgetOk = speedSetOk && m_clipSpeed && m_clipSpeedApply
        && m_clipSpeed->isEnabled() && m_clipSpeedApply->isEnabled()
        && qFuzzyCompare(m_clipSpeed->value(), 2.0)
        && m_clipSpeedTarget && m_clipSpeedTarget->text().contains(speedClipId)
        && m_clipSpeedInfo && m_clipSpeedInfo->text().contains(QStringLiteral("At 2.00x: %1 frames").arg(speedExpectedAfter));
    const bool speedRejectOk = !speedClipId.isEmpty()
        && !applySetClipSpeed(speedTrackId, speedClipId, 0.0)
        && !applySetClipSpeed(speedTrackId, speedClipId, 20.5)
        && !applySetClipSpeed(speedTrackId, speedClipId, 2.0)
        && !applySetClipSpeed(speedTrackId, QStringLiteral("no-such-clip"), 2.0)
        && qFuzzyCompare(m_clipSpeed ? m_clipSpeed->value() : 0.0, 2.0)
        && qFuzzyCompare(findClip(speedTrackId, speedClipId).value(QStringLiteral("speed")).toDouble(), 2.0);
    undo();
    const QJsonObject speedClipUndo = findClip(speedTrackId, speedClipId);
    const bool speedUndoOk = speedApply
        && qFuzzyCompare(speedClipUndo.value(QStringLiteral("speed")).toDouble(), speedBefore)
        && speedClipUndo.value(QStringLiteral("duration")).toInt() == speedClipBefore
        && m_clipSpeed && qFuzzyCompare(m_clipSpeed->value(), speedBefore);
    redo();
    const QJsonObject speedClipRedo = findClip(speedTrackId, speedClipId);
    const bool speedRedoOk = speedApply
        && qFuzzyCompare(speedClipRedo.value(QStringLiteral("speed")).toDouble(), 2.0)
        && speedClipRedo.value(QStringLiteral("duration")).toInt() == speedExpectedAfter;
    undo();
    const bool speedAllOk = speedSetOk && speedWidgetOk && speedRejectOk && speedUndoOk && speedRedoOk;

    // ---- Slice 9: speed ramp (stepped timewarp segments on one clip) --------
    const QString rampClip2 = speedClipId + QStringLiteral("-ramp2");
    const int rampTotalSource = qRound(double(speedClipBefore) * speedBefore);
    const int rampSplit = qRound(0.5 * double(rampTotalSource));
    const int rampDur0 = qMax(1, qRound(double(rampSplit) / 0.5));
    const int rampDur1 = qMax(1, qRound(double(rampTotalSource - rampSplit) / 2.0));
    bool rampSet = false;
    bool rampWidgetOk = false;
    bool rampReject = false;
    bool rampUndoOk = false;
    if (!speedClipId.isEmpty() && m_clipRamp && m_clipRampApply) {
        m_clipRamp->setText(QStringLiteral("0:0.5, 0.5:2"));
        rampSet = applySetClipSpeedRamp(speedTrackId, speedClipId, m_clipRamp->text());
        const QJsonObject rampFirst = findClip(speedTrackId, speedClipId);
        const QJsonObject rampSecond = findClip(speedTrackId, rampClip2);
        rampWidgetOk = rampSet
            && qFuzzyCompare(rampFirst.value(QStringLiteral("speed")).toDouble(), 0.5)
            && rampFirst.value(QStringLiteral("duration")).toInt() == rampDur0
            && qFuzzyCompare(rampSecond.value(QStringLiteral("speed")).toDouble(), 2.0)
            && rampSecond.value(QStringLiteral("start")).toInt() == rampDur0
            && rampSecond.value(QStringLiteral("duration")).toInt() == rampDur1
            && m_clipRamp->isEnabled() && m_clipRampApply->isEnabled();
        rampReject = !applySetClipSpeedRamp(speedTrackId, speedClipId, QStringLiteral("0:0.5"))
            && !applySetClipSpeedRamp(speedTrackId, speedClipId, QStringLiteral("bogus"))
            && qFuzzyCompare(findClip(speedTrackId, rampClip2)
                                 .value(QStringLiteral("speed"))
                                 .toDouble(),
                             2.0);
        undo();
        const QJsonObject rampUndo = findClip(speedTrackId, speedClipId);
        rampUndoOk = qFuzzyCompare(rampUndo.value(QStringLiteral("speed")).toDouble(), speedBefore)
            && rampUndo.value(QStringLiteral("duration")).toInt() == speedClipBefore
            && findClip(speedTrackId, rampClip2).isEmpty();
    }
    const bool rampAllOk = rampSet && rampWidgetOk && rampReject && rampUndoOk;

    // ---- Slice 9: J/L cut (roll an audio cut point between adjacent clips) ----
    QString jlTrackId;
    QString jlOutId;
    int jlDuration = 0;
    int jlStart = 0;
    for (const QJsonValue &trackValue : m_status.value(QStringLiteral("tracks")).toArray()) {
        const QJsonObject trackObj = trackValue.toObject();
        if (trackObj.value(QStringLiteral("kind")).toString() != QStringLiteral("audio")) {
            continue;
        }
        for (const QJsonValue &clipValue : trackObj.value(QStringLiteral("clips")).toArray()) {
            const QJsonObject clipObj = clipValue.toObject();
            if (clipObj.value(QStringLiteral("duration")).toInt() >= 60) {
                jlTrackId = trackObj.value(QStringLiteral("id")).toString();
                jlOutId = clipObj.value(QStringLiteral("id")).toString();
                jlDuration = clipObj.value(QStringLiteral("duration")).toInt();
                jlStart = clipObj.value(QStringLiteral("start")).toInt();
                break;
            }
        }
        if (!jlOutId.isEmpty()) {
            break;
        }
    }
    const int jlHalf = jlDuration / 2;
    const QString jlInId = QStringLiteral("jl-in-smoke");
    QString jlError;
    const bool jlSplit = !jlOutId.isEmpty()
        && commitOperations(QStringLiteral("split for J/L cut smoke"),
                            QJsonArray{QJsonObject{
                                {QStringLiteral("op"), QStringLiteral("split_clip")},
                                {QStringLiteral("track_id"), jlTrackId},
                                {QStringLiteral("clip_id"), jlOutId},
                                {QStringLiteral("at"), jlStart + jlHalf},
                                {QStringLiteral("new_clip_id"), jlInId},
                            }},
                            &jlError);
    const int jlInSourceBefore = jlSplit
        ? findClip(jlTrackId, jlInId).value(QStringLiteral("source_in")).toInt() : -1;
    JlCutDialog jlDialog(jlTrackId, jlOutId, jlInId, this);
    const bool jlDialogOk = jlSplit
        && jlDialog.frames() == 10 && jlDialog.validate().isEmpty()
        && jlDialog.findChild<QSpinBox *>(QStringLiteral("jlCutFrames")) != nullptr
        && (jlDialog.setFrames(0), !jlDialog.validate().isEmpty())
        && (jlDialog.setFrames(-7), jlDialog.validate().isEmpty() && jlDialog.frames() == -7);
    if (jlSplit) {
        onClipSelected(jlTrackId, jlOutId);
    }
    const bool jlJApply = jlSplit && applyJlCut(jlTrackId, jlOutId, jlInId, 10);
    const QJsonObject jlOutJ = jlSplit ? findClip(jlTrackId, jlOutId) : QJsonObject();
    const QJsonObject jlInJ = jlSplit ? findClip(jlTrackId, jlInId) : QJsonObject();
    const bool jlJOk = jlJApply
        && jlOutJ.value(QStringLiteral("duration")).toInt() == jlHalf - 10
        && jlOutJ.value(QStringLiteral("start")).toInt() == jlStart
        && jlInJ.value(QStringLiteral("start")).toInt() == jlStart + jlHalf - 10
        && jlInJ.value(QStringLiteral("duration")).toInt() == jlHalf + 10
        && jlInJ.value(QStringLiteral("source_in")).toInt() == jlInSourceBefore - 10;
    const bool jlRejectOk = jlSplit
        && !applyJlCut(jlTrackId, jlOutId, jlInId, 0)
        && !applyJlCut(QStringLiteral("v1"), jlOutId, jlInId, 10)
        && !applyJlCut(jlTrackId, jlInId, jlOutId, 10)
        && !applyJlCut(jlTrackId, jlOutId, QStringLiteral("jl-missing"), 10)
        && findClip(jlTrackId, jlInId).value(QStringLiteral("source_in")).toInt()
            == jlInSourceBefore - 10;
    undo();
    const QJsonObject jlOutUndo = jlSplit ? findClip(jlTrackId, jlOutId) : QJsonObject();
    const QJsonObject jlInUndo = jlSplit ? findClip(jlTrackId, jlInId) : QJsonObject();
    const bool jlUndoOk = jlJApply
        && jlOutUndo.value(QStringLiteral("duration")).toInt() == jlHalf
        && jlInUndo.value(QStringLiteral("start")).toInt() == jlStart + jlHalf
        && jlInUndo.value(QStringLiteral("source_in")).toInt() == jlInSourceBefore;
    redo();
    const bool jlRedoOk = jlJApply
        && findClip(jlTrackId, jlOutId).value(QStringLiteral("duration")).toInt() == jlHalf - 10
        && findClip(jlTrackId, jlInId).value(QStringLiteral("start")).toInt() == jlStart + jlHalf - 10;
    undo();
    const bool jlLApply = jlSplit && applyJlCut(jlTrackId, jlOutId, jlInId, -5);
    const QJsonObject jlOutL = jlSplit ? findClip(jlTrackId, jlOutId) : QJsonObject();
    const QJsonObject jlInL = jlSplit ? findClip(jlTrackId, jlInId) : QJsonObject();
    const bool jlLOk = jlLApply
        && jlOutL.value(QStringLiteral("duration")).toInt() == jlHalf + 5
        && jlInL.value(QStringLiteral("start")).toInt() == jlStart + jlHalf + 5
        && jlInL.value(QStringLiteral("duration")).toInt() == jlHalf - 5
        && jlInL.value(QStringLiteral("source_in")).toInt() == jlInSourceBefore + 5;
    undo();
    undo();
    const bool jlRestoreOk = jlSplit
        && findClip(jlTrackId, jlOutId).value(QStringLiteral("duration")).toInt() == jlDuration
        && findClip(jlTrackId, jlOutId).value(QStringLiteral("start")).toInt() == jlStart
        && findClip(jlTrackId, jlInId).isEmpty();
    const bool jlAllOk = jlSplit && jlDialogOk && jlJOk && jlRejectOk && jlUndoOk && jlRedoOk
        && jlLOk && jlRestoreOk;
    if (jlSplit) {
        onClipSelected(QStringLiteral("v1"), QStringLiteral("c2-2"));
    }

    // ---- Slice 10: colour scopes from a real rendered frame ----
    bool scopesOk = false;
    int scopesWidth = 0;
    int scopesHeight = 0;
    int scopesPixels = 0;
    int scopesLumaBins = 0;
    double scopesMeanLuma = 0.0;
    if (m_scopeWidget && m_scopeInfo && m_scopeRefresh && !m_session.sessionDir().isEmpty()) {
        refreshScopes();
        const QJsonObject report = m_scopeWidget->report();
        scopesWidth = report.value(QStringLiteral("width")).toInt();
        scopesHeight = report.value(QStringLiteral("height")).toInt();
        scopesPixels = report.value(QStringLiteral("pixels")).toInt();
        scopesMeanLuma = report.value(QStringLiteral("mean_luma")).toDouble();
        const QJsonObject histogram = report.value(QStringLiteral("histogram")).toObject();
        const QJsonArray lumaBins = histogram.value(QStringLiteral("luma")).toArray();
        scopesLumaBins = lumaBins.size();
        const auto scopeSum = [](const QJsonArray &values) {
            double sum = 0.0;
            for (const QJsonValue &entry : values) {
                sum += entry.toDouble();
            }
            return sum;
        };
        const QJsonArray waveformCounts = report.value(QStringLiteral("waveform")).toObject()
                                              .value(QStringLiteral("counts")).toArray();
        const QJsonArray vectorCounts = report.value(QStringLiteral("vectorscope")).toObject()
                                            .value(QStringLiteral("counts")).toArray();
        const double pixels = double(scopesPixels);
        scopesOk = scopesPixels > 0
            && scopesWidth == 480 && scopesHeight == 270
            && scopesPixels == scopesWidth * scopesHeight
            && scopesLumaBins == 64
            && histogram.value(QStringLiteral("r")).toArray().size() == 64
            && std::fabs(scopeSum(lumaBins) - pixels) < 0.5
            && waveformCounts.size() == 64 * 32
            && std::fabs(scopeSum(waveformCounts) - pixels) < 0.5
            && vectorCounts.size() == 16 * 16
            && std::fabs(scopeSum(vectorCounts) - pixels) < 0.5
            && scopesMeanLuma >= 0.0 && scopesMeanLuma <= 255.0
            && m_scopeInfo->text().contains(QStringLiteral("luma"), Qt::CaseInsensitive)
            && m_scopeRefresh->isEnabled();
    }

    // ---- Slice 10: lift/gamma/gain colour grade through the Inspector Colour tab ----
    bool gradeOk = false;
    int gradeEffects = 0;
    double gradeGainR = 0.0;
    if (m_colorPreset && m_colorApply && m_colorReset && m_colorInfo && !m_session.sessionDir().isEmpty()) {
        onClipSelected(QStringLiteral("v1"), QStringLiteral("c2-2"));
        const QJsonObject warm{
            {QStringLiteral("lift"), QJsonArray{0.02, 0.01, 0.0}},
            {QStringLiteral("gamma"), QJsonArray{1.02, 1.0, 0.97}},
            {QStringLiteral("gain"), QJsonArray{1.08, 1.03, 0.94}},
        };
        const bool applied = applySetClipGrade(QStringLiteral("v1"), QStringLiteral("c2-2"), warm);
        const QJsonObject clip = findClip(QStringLiteral("v1"), QStringLiteral("c2-2"));
        QJsonObject fx;
        for (const QJsonValue &value : clip.value(QStringLiteral("effects")).toArray()) {
            if (value.toObject().value(QStringLiteral("id")).toString() == QStringLiteral("grade-lgg")) {
                fx = value.toObject();
                gradeEffects += 1;
            }
        }
        gradeGainR = fx.value(QStringLiteral("params")).toObject().value(QStringLiteral("gain_r")).toDouble();
        const bool controlsOk = m_colorPreset->currentData().toString() == QStringLiteral("warm")
            && qAbs(m_colorGain[0]->value() - 1.08) < 0.001
            && qAbs(m_colorLift[1]->value() - 0.01) < 0.001
            && m_colorInfo->text().contains(QStringLiteral("graded"));
        // Out-of-range grades and audio clips are refused through the helper.
        const bool rejected = !applySetClipGrade(QStringLiteral("a2"), QStringLiteral("c2"), warm)
            && !applySetClipGrade(QStringLiteral("v1"), QStringLiteral("c2-2"),
                                  QJsonObject{
                                      {QStringLiteral("lift"), QJsonArray{0.0, 0.0, 0.0}},
                                      {QStringLiteral("gamma"), QJsonArray{1.0, 1.0, 1.0}},
                                      {QStringLiteral("gain"), QJsonArray{6.0, 1.0, 1.0}},
                                  });
        undo();
        bool removed = true;
        for (const QJsonValue &value : findClip(QStringLiteral("v1"), QStringLiteral("c2-2"))
                                          .value(QStringLiteral("effects")).toArray()) {
            if (value.toObject().value(QStringLiteral("id")).toString() == QStringLiteral("grade-lgg")) {
                removed = false;
            }
        }
        gradeOk = applied && controlsOk && rejected && removed && gradeEffects == 1
            && fx.value(QStringLiteral("id")).toString() == QStringLiteral("grade-lgg")
            && fx.value(QStringLiteral("service")).toString() == QStringLiteral("lift_gamma_gain")
            && qAbs(gradeGainR - 1.08) < 0.001;
        onClipSelected(QStringLiteral("v1"), QStringLiteral("c2-2"));
    }

    // ---- Slice 10: 3D LUT authoring through the Inspector Colour tab ----
    bool lutOk = false;
    int lutEffects = 0;
    if (m_lutPath && m_lutApply && m_lutClear && m_lutInfo && !m_session.sessionDir().isEmpty()) {
        onClipSelected(QStringLiteral("v1"), QStringLiteral("c2-2"));
        const QString lutFile = m_session.sessionDir() + QStringLiteral("/exports/smoke-look.cube");
        QDir().mkpath(m_session.sessionDir() + QStringLiteral("/exports"));
        QFile cube(lutFile);
        if (cube.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
            cube.write("TITLE \"smoke\"\nLUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n"
                       "1 0 0\n1 0 1\n1 1 0\n1 1 1\n");
            cube.close();
            const bool applied = applySetClipLut(QStringLiteral("v1"), QStringLiteral("c2-2"), lutFile);
            QJsonObject fx;
            for (const QJsonValue &value : findClip(QStringLiteral("v1"), QStringLiteral("c2-2"))
                                              .value(QStringLiteral("effects")).toArray()) {
                if (value.toObject().value(QStringLiteral("id")).toString() == QStringLiteral("grade-lut")) {
                    fx = value.toObject();
                    lutEffects += 1;
                }
            }
            const QString stored = fx.value(QStringLiteral("params")).toObject()
                                       .value(QStringLiteral("av.file")).toString();
            const bool controlsOk = m_lutInfo->text().contains(QStringLiteral("smoke-look.cube"))
                && m_lutPath->text() == QFileInfo(lutFile).absoluteFilePath()
                && m_lutClear->isEnabled();
            const bool rejected = !applySetClipLut(QStringLiteral("v1"), QStringLiteral("c2-2"),
                                                   m_session.sessionDir() + QStringLiteral("/exports/missing.cube"))
                && !applySetClipLut(QStringLiteral("v1"), QStringLiteral("c2-2"),
                                    m_session.sessionDir() + QStringLiteral("/exports/smoke-look.png"))
                && !applySetClipLut(QStringLiteral("a2"), QStringLiteral("c2"), lutFile);
            const bool cleared = applySetClipLut(QStringLiteral("v1"), QStringLiteral("c2-2"), QString());
            undo();
            bool restored = false;
            for (const QJsonValue &value : findClip(QStringLiteral("v1"), QStringLiteral("c2-2"))
                                              .value(QStringLiteral("effects")).toArray()) {
                if (value.toObject().value(QStringLiteral("id")).toString() == QStringLiteral("grade-lut")) {
                    restored = true;
                }
            }
            undo();
            bool removed = true;
            for (const QJsonValue &value : findClip(QStringLiteral("v1"), QStringLiteral("c2-2"))
                                              .value(QStringLiteral("effects")).toArray()) {
                if (value.toObject().value(QStringLiteral("id")).toString() == QStringLiteral("grade-lut")) {
                    removed = false;
                }
            }
            lutOk = applied && controlsOk && rejected && cleared && restored && removed
                && lutEffects == 1
                && fx.value(QStringLiteral("service")).toString() == QStringLiteral("avfilter.lut3d")
                && stored == QFileInfo(lutFile).absoluteFilePath();
            onClipSelected(QStringLiteral("v1"), QStringLiteral("c2-2"));
        }
    }

    // ---- Slice 10: motion zoom/position through the Inspector Motion tab ----
    bool motionOk = false;
    int motionEffects = 0;
    if (m_motionPreset && m_motionApply && m_motionReset && m_motionInfo && !m_session.sessionDir().isEmpty()) {
        onClipSelected(QStringLiteral("v1"), QStringLiteral("c2-2"));
        const QJsonObject right{
            {QStringLiteral("zoom"), 1.4},
            {QStringLiteral("center_x"), 0.58},
            {QStringLiteral("center_y"), 0.5},
        };
        const bool applied = applySetClipMotion(QStringLiteral("v1"), QStringLiteral("c2-2"), right);
        const QJsonObject clip = findClip(QStringLiteral("v1"), QStringLiteral("c2-2"));
        QJsonObject fx;
        for (const QJsonValue &value : clip.value(QStringLiteral("effects")).toArray()) {
            if (value.toObject().value(QStringLiteral("id")).toString() == QStringLiteral("motion-qtblend")) {
                fx = value.toObject();
                motionEffects += 1;
            }
        }
        const bool controlsOk = m_motionPreset->currentData().toString() == QStringLiteral("right")
            && qAbs(m_motionZoom->value() - 1.4) < 0.001
            && qAbs(m_motionCenterX->value() - 0.58) < 0.001
            && m_motionInfo->text().contains(QStringLiteral("repositioned"));
        const bool rejected = !applySetClipMotion(
                                  QStringLiteral("a2"), QStringLiteral("c2"),
                                  QJsonObject{{QStringLiteral("zoom"), 1.5},
                                              {QStringLiteral("center_x"), 0.5},
                                              {QStringLiteral("center_y"), 0.5}})
            && !applySetClipMotion(
                QStringLiteral("v1"), QStringLiteral("c2-2"),
                QJsonObject{{QStringLiteral("zoom"), 0.0},
                            {QStringLiteral("center_x"), 0.5},
                            {QStringLiteral("center_y"), 0.5}});
        undo();
        bool removed = true;
        for (const QJsonValue &value : findClip(QStringLiteral("v1"), QStringLiteral("c2-2"))
                                          .value(QStringLiteral("effects")).toArray()) {
            if (value.toObject().value(QStringLiteral("id")).toString() == QStringLiteral("motion-qtblend")) {
                removed = false;
            }
        }
        motionOk = applied && controlsOk && rejected && removed && motionEffects == 1
            && fx.value(QStringLiteral("service")).toString() == QStringLiteral("qtblend")
            && fx.value(QStringLiteral("params")).toObject().value(QStringLiteral("rect")).toString()
                == QStringLiteral("22.286%/14.286%:71.429%x71.429%:100");
        onClipSelected(QStringLiteral("v1"), QStringLiteral("c2-2"));
    }

    // ---- Slice 11: style templates (File > Apply Style Template) ----------
    bool styleOk = false;
    int styleGrades = 0;
    int styleMotions = 0;
    if (m_actStyleMenu && m_actStyleMenu->isEnabled() && !m_session.sessionDir().isEmpty()) {
        const bool applied = applyStyleTemplate(QStringLiteral("vlog-warm"));
        QJsonObject gradeFx;
        QJsonObject motionFx;
        for (const QJsonValue &value : findClip(QStringLiteral("v1"), QStringLiteral("c2-2"))
                                          .value(QStringLiteral("effects")).toArray()) {
            const QJsonObject fx = value.toObject();
            if (fx.value(QStringLiteral("id")).toString() == QStringLiteral("grade-lgg")) {
                gradeFx = fx;
                styleGrades += 1;
            }
            if (fx.value(QStringLiteral("id")).toString() == QStringLiteral("motion-qtblend")) {
                motionFx = fx;
                styleMotions += 1;
            }
        }
        const bool appliedOk = gradeFx.value(QStringLiteral("params")).toObject()
                                       .value(QStringLiteral("gain_r")).toDouble() == 1.08
            && motionFx.value(QStringLiteral("params")).toObject()
                       .value(QStringLiteral("rect")).toString()
                == QStringLiteral("10.000%/10.000%:80.000%x80.000%:100");
        // Re-applying is a no-op error, unknown templates and missing
        // references are rejected, and nothing changes on screen.
        const bool rejected =
            !applyStyleTemplate(QStringLiteral("vlog-warm"))
            && !applyStyleTemplate(QStringLiteral("nope"))
            && !applyStyleFromReference(m_session.sessionDir() + QStringLiteral("/exports/missing.kdenlive"));
        undo();
        bool removed = true;
        for (const QJsonValue &value : findClip(QStringLiteral("v1"), QStringLiteral("c2-2"))
                                          .value(QStringLiteral("effects")).toArray()) {
            const QString id = value.toObject().value(QStringLiteral("id")).toString();
            if (id == QStringLiteral("grade-lgg") || id == QStringLiteral("motion-qtblend")) {
                removed = false;
            }
        }
        styleOk = applied && appliedOk && rejected && removed
            && styleGrades == 1 && styleMotions == 1;
        onClipSelected(QStringLiteral("v1"), QStringLiteral("c2-2"));
    }

    // ---- Slice 11: auto re-cut to template/reference pacing ---------------
    bool recutOk = false;
    int recutShots = 0;
    int recutGrades = 0;
    int recutMotions = 0;
    if (m_actRecutMenu && m_actRecutMenu->isEnabled() && !m_session.sessionDir().isEmpty()) {
        // Re-cut into the first empty unlocked video track; the av fixture
        // has an empty v2, and smoke.ps1 adds the real 5-frame s-blue source.
        QString recutTrackId;
        for (const QJsonValue &value : m_status.value(QStringLiteral("tracks")).toArray()) {
            const QJsonObject track = value.toObject();
            if (track.value(QStringLiteral("kind")).toString() == QStringLiteral("video")
                && !track.value(QStringLiteral("locked")).toBool()
                && track.value(QStringLiteral("clips")).toArray().isEmpty()) {
                recutTrackId = track.value(QStringLiteral("id")).toString();
                break;
            }
        }
        // A dry run through the RPC names the plan without editing anything.
        const RpcReply dryReply = m_session.rpc().call(
            QStringLiteral("style.recut"),
            QJsonObject{{QStringLiteral("template"), QStringLiteral("social-fast")},
                        {QStringLiteral("track_id"), recutTrackId},
                        {QStringLiteral("dry_run"), true}});
        const QJsonObject dry = dryReply.result.toObject();
        const bool dryOk = dryReply.ok && !dry.value(QStringLiteral("applied")).toBool()
            && dry.value(QStringLiteral("dry_run")).toBool()
            && dry.value(QStringLiteral("shots")).toInt() == 1
            && dry.value(QStringLiteral("total_frames")).toInt() == 5
            && dry.value(QStringLiteral("sources_used")).toInt() == 1;
        const bool applied = !recutTrackId.isEmpty()
            && applyRecutParams(QJsonObject{{QStringLiteral("template"), QStringLiteral("social-fast")},
                                            {QStringLiteral("track_id"), recutTrackId}});
        QJsonObject recutClip;
        for (const QJsonValue &value : findTrackObject(m_status, recutTrackId)
                                          .value(QStringLiteral("clips")).toArray()) {
            const QJsonObject clip = value.toObject();
            if (clip.value(QStringLiteral("id")).toString() == QStringLiteral("recut-001")) {
                recutClip = clip;
            }
        }
        for (const QJsonValue &value : recutClip.value(QStringLiteral("effects")).toArray()) {
            const QJsonObject fx = value.toObject();
            const QString id = fx.value(QStringLiteral("id")).toString();
            if (id == QStringLiteral("grade-lgg") || id.startsWith(QStringLiteral("grade-lgg-"))) {
                recutGrades += 1;
            }
            if (id == QStringLiteral("motion-qtblend")
                || id.startsWith(QStringLiteral("motion-qtblend-"))) {
                recutMotions += 1;
            }
        }
        const bool clipOk = !recutClip.isEmpty()
            && recutClip.value(QStringLiteral("source_id")).toString() == QStringLiteral("s-blue")
            && recutClip.value(QStringLiteral("start")).toInt() == 0
            && recutClip.value(QStringLiteral("duration")).toInt() == 5;
        recutShots = clipOk ? 1 : 0;
        // Unknown templates and missing references are refused without edits.
        const bool recutRejected = !applyRecutTemplate(QStringLiteral("nope"))
            && !applyRecutParams(QJsonObject{
                {QStringLiteral("reference"),
                 m_session.sessionDir() + QStringLiteral("/exports/missing.kdenlive")}});
        undo();
        const bool recutCleared = findTrackObject(m_status, recutTrackId)
                                      .value(QStringLiteral("clips")).toArray().isEmpty();
        recutOk = dryOk && applied && clipOk && recutRejected && recutCleared
            && recutGrades == 1 && recutMotions == 1;
        onClipSelected(QStringLiteral("v1"), QStringLiteral("c2-2"));
    }

    // ---- Slice 10: keyframe graph editor (Inspector Keyframes tab) --------
    bool kfGraphOk = false;
    int kfGraphPoints = 0;
    if (m_kfEffectCombo && m_kfGraph && m_kfApply && m_kfInterp && !m_session.sessionDir().isEmpty()) {
        onClipSelected(QStringLiteral("v1"), QStringLiteral("c2-2"));
        // Find the brightness effect's animated `level` parameter.
        int kfIndex = -1;
        for (int i = 0; i < m_kfEffectCombo->count(); ++i) {
            if (m_kfEffectCombo->itemData(i).toJsonObject().value(QStringLiteral("key")).toString()
                == QStringLiteral("fx-brightness-1/level")) {
                kfIndex = i;
            }
        }
        bool loadedOk = false;
        if (kfIndex >= 0) {
            m_kfEffectCombo->setCurrentIndex(kfIndex);
            loadedOk = m_kfGraph->pointCount() == 2
                && m_kfGraph->durationFrames() == 500
                && m_kfGraph->selectedFrame() == 0
                && qAbs(m_kfGraph->selectedValue() - 1.0) < 1e-9;
            // The second point (frame 24, value 2.5) was authored as smooth.
            m_kfGraph->selectIndex(1);
            loadedOk = loadedOk && m_kfGraph->selectedFrame() == 24
                && qAbs(m_kfGraph->selectedValue() - 2.5) < 1e-9
                && m_kfGraph->selectedInterpolation() == QStringLiteral("smooth")
                && m_kfInterp->currentData().toString() == QStringLiteral("smooth");
            // Add a middle keyframe, give it an easing, and check neighbours
            // cannot be crossed or overlapped.
            m_kfGraph->addPoint(12, 1.75);
            m_kfGraph->setSelectedInterpolation(QStringLiteral("quadratic_in_out"));
            const bool addedOk = m_kfGraph->pointCount() == 3
                && m_kfGraph->selectedFrame() == 12
                && m_kfInterp->currentData().toString() == QStringLiteral("quadratic_in_out")
                && qAbs(m_kfGraph->valueAt(6) - 1.375) < 1e-9;
            m_kfGraph->selectIndex(2);
            m_kfGraph->moveSelected(0, 2.4);
            const bool clampOk = m_kfGraph->selectedFrame() == 13;
            m_kfGraph->moveSelected(24, 2.5);
            // A single-keyframe curve refuses to be emptied.
            KeyframeGraph singleGraph;
            singleGraph.setKeyframes(QJsonArray{QJsonObject{{QStringLiteral("frame"), 0},
                                                            {QStringLiteral("value"), 1.0},
                                                            {QStringLiteral("interpolation"), QStringLiteral("linear")}}},
                                     50);
            const bool removeGuard = !singleGraph.removeSelected() && singleGraph.pointCount() == 1;
            // Apply commits the curve as typed keyframes on the effect.
            const bool appliedOk = applyKeyframeEdits();
            const QJsonObject clip = findClipObject(m_status, QStringLiteral("v1"), QStringLiteral("c2-2"));
            QJsonObject brightnessFx;
            for (const QJsonValue &value : clip.value(QStringLiteral("effects")).toArray()) {
                if (value.toObject().value(QStringLiteral("id")).toString() == QStringLiteral("fx-brightness-1")) {
                    brightnessFx = value.toObject();
                }
            }
            const QJsonArray savedKf = brightnessFx.value(QStringLiteral("keyframes")).toArray();
            kfGraphPoints = savedKf.size();
            const bool savedOk = brightnessFx.value(QStringLiteral("keyframe_param")).toString() == QStringLiteral("level")
                && !brightnessFx.value(QStringLiteral("params")).toObject().contains(QStringLiteral("level"))
                && savedKf.size() == 3
                && savedKf.at(0).toObject().value(QStringLiteral("frame")).toInt() == 0
                && savedKf.at(1).toObject().value(QStringLiteral("frame")).toInt() == 12
                && qAbs(savedKf.at(1).toObject().value(QStringLiteral("value")).toDouble() - 1.75) < 1e-9
                && savedKf.at(1).toObject().value(QStringLiteral("interpolation")).toString()
                       == QStringLiteral("quadratic_in_out")
                && savedKf.at(2).toObject().value(QStringLiteral("frame")).toInt() == 24;
            // Undo restores the two-keyframe curve and reloads the editor.
            undo();
            const bool undoOk = m_kfGraph->pointCount() == 2
                && m_kfGraph->selectedFrame() == 0
                && m_kfGraph->durationFrames() == 500;
            kfGraphOk = loadedOk && addedOk && clampOk && removeGuard && appliedOk && savedOk && undoOk;
        }
        onClipSelected(QStringLiteral("v1"), QStringLiteral("c2-2"));
    }

    // ---- Slice 12: CMX3600 EDL export through the File menu action helper ----
    bool edlOk = false;
    int edlEvents = 0;
    if (m_actExportEdl && m_actExportEdl->isEnabled() && !m_session.sessionDir().isEmpty()) {
        const QString edlOut = m_session.sessionDir() + QStringLiteral("/exports/smoke-timeline.edl");
        const QJsonObject edlResult = exportEdlTo(edlOut, QStringLiteral("Smoke EDL"));
        edlEvents = edlResult.value(QStringLiteral("events")).toInt();
        QFile edlFile(edlOut);
        const QString edlText = edlFile.open(QIODevice::ReadOnly)
            ? QString::fromUtf8(edlFile.readAll()) : QString();
        edlOk = edlEvents == 2
            && edlResult.value(QStringLiteral("fps")).toInt() == 25
            && edlResult.value(QStringLiteral("title")).toString() == QStringLiteral("Smoke EDL")
            && edlText.startsWith(QStringLiteral("TITLE: Smoke EDL\nFCM: NON-DROP FRAME\n\n"))
            && edlText.contains(QStringLiteral(" V     C        "))
            && edlText.contains(QStringLiteral(" A2    C        "))
            && edlText.count(QStringLiteral("* FROM CLIP NAME:")) == 2;
    }

    // ---- Slice 12: FCPXML export through the File menu action helper ------
    bool fcpxmlOk = false;
    int fcpxmlClips = 0;
    int fcpxmlAssets = 0;
    if (m_actExportFcpxml && m_actExportFcpxml->isEnabled() && !m_session.sessionDir().isEmpty()) {
        const QString fcpxmlOut = m_session.sessionDir() + QStringLiteral("/exports/smoke-timeline.fcpxml");
        const QJsonObject fcpxmlResult = exportFcpxmlTo(fcpxmlOut, QStringLiteral("Smoke FCPXML"));
        fcpxmlClips = fcpxmlResult.value(QStringLiteral("clips")).toInt();
        fcpxmlAssets = fcpxmlResult.value(QStringLiteral("assets")).toInt();
        QFile fcpxmlFile(fcpxmlOut);
        const QString fcpxmlText = fcpxmlFile.open(QIODevice::ReadOnly)
            ? QString::fromUtf8(fcpxmlFile.readAll()) : QString();
        // The smoke timeline holds the av fixture's two blipflash generator
        // clips, so FCPXML skips both with warnings and writes one spine gap.
        fcpxmlOk = fcpxmlResult.value(QStringLiteral("title")).toString() == QStringLiteral("Smoke FCPXML")
            && fcpxmlResult.value(QStringLiteral("format")).toString() == QStringLiteral("FFVideoFormat1080p25")
            && fcpxmlResult.value(QStringLiteral("duration_frames")).toInt() == 500
            && fcpxmlClips == 0 && fcpxmlAssets == 0
            && fcpxmlResult.value(QStringLiteral("warnings")).toArray().size() == 2
            && fcpxmlResult.value(QStringLiteral("bytes")).toInteger() == fcpxmlText.toUtf8().size()
            && fcpxmlText.startsWith(QStringLiteral("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE fcpxml>\n<fcpxml version=\"1.10\">\n"))
            && fcpxmlText.contains(QStringLiteral("<event name=\"Smoke FCPXML\">"))
            && fcpxmlText.contains(QStringLiteral("<spine>"))
            && fcpxmlText.contains(QStringLiteral("<gap offset=\"0s\" duration=\"20s\"/>"))
            && fcpxmlText.endsWith(QStringLiteral("</fcpxml>\n"));
    }

    // ---- Slice 12: CMX3600 EDL import through the File menu action --------
    bool edlImportOk = false;
    int edlImportEvents = 0;
    int edlImportSkipped = 0;
    if (m_actImportEdl && m_actImportEdl->isEnabled() && !m_session.sessionDir().isEmpty()) {
        const QString sessionDir = m_session.sessionDir();
        // Place the imported event one second after the current timeline end
        // on V1 so it cannot overlap any existing clip. Reel BLUE matches the
        // existing s-blue bin source (blue.mp4), so no new source is added.
        const int recIn = qMax(0, m_status.value(QStringLiteral("duration_frames")).toInt()) + 25;
        const int recOut = recIn + 25;
        // Source range 00:00:00:10..00:00:01:20 is 35 frames against a
        // 25-frame record range, so import reports a speed/range warning.
        const QString edlText = QStringLiteral(
            "TITLE: Smoke Import\nFCM: NON-DROP FRAME\n\n"
            "001  BLUE  V     C        00:00:00:10 00:00:01:20 %1 %2\n"
            "* FROM CLIP NAME: EDL Shot One\n"
            "002  AX    V     C        00:00:00:00 00:00:01:00 %3 %4\n")
            .arg(Timecode::format(recIn, 25.0), Timecode::format(recOut, 25.0),
                 Timecode::format(recOut + 25, 25.0), Timecode::format(recOut + 50, 25.0));
        const QString edlPath = sessionDir + QStringLiteral("/import.edl");
        QFile edlFile(edlPath);
        if (edlFile.open(QIODevice::WriteOnly)) {
            edlFile.write(edlText.toUtf8());
            edlFile.close();
        }
        const QJsonObject importResult = importEdlFile(edlPath, QStringLiteral("smoke EDL import"));
        edlImportEvents = importResult.value(QStringLiteral("events")).toInt();
        edlImportSkipped = importResult.value(QStringLiteral("skipped")).toInt();
        const QJsonArray importWarnings = importResult.value(QStringLiteral("warnings")).toArray();
        const QJsonObject importedClip = findClipObject(m_status, QStringLiteral("v1"), QStringLiteral("edl-001"));
        edlImportOk = importResult.value(QStringLiteral("status")).toString() == QStringLiteral("committed")
            && importResult.value(QStringLiteral("title")).toString() == QStringLiteral("Smoke Import")
            && importResult.value(QStringLiteral("fps")).toInt() == 25
            && edlImportEvents == 1 && edlImportSkipped == 1
            && importResult.value(QStringLiteral("sources_created")).toInt() == 0
            && importResult.value(QStringLiteral("tracks_created")).toInt() == 0
            && importWarnings.size() == 2
            && importedClip.value(QStringLiteral("source_id")).toString() == QStringLiteral("s-blue")
            && importedClip.value(QStringLiteral("start")).toInt() == recIn
            && importedClip.value(QStringLiteral("duration")).toInt() == 25
            && importedClip.value(QStringLiteral("source_in")).toInt() == 10
            && importedClip.value(QStringLiteral("label")).toString() == QStringLiteral("EDL Shot One");
    }

    // ---- Slice 12: FCPXML import through the File menu action -------------
    bool fcpxmlImportOk = false;
    int fcpxmlImportClips = 0;
    int fcpxmlImportSkipped = 0;
    if (m_actImportFcpxml && m_actImportFcpxml->isEnabled() && !m_session.sessionDir().isEmpty()) {
        const QString sessionDir = m_session.sessionDir();
        // Place the spine clip after the imported EDL clip on V1. The asset is
        // named after the existing s-blue source (blue.mp4), so no new bin
        // source is added (the proxy check later expects the proxy set as is).
        const int fcStart = qMax(0, m_status.value(QStringLiteral("duration_frames")).toInt()) + 25;
        const QString fcStartTime = QString::number(fcStart) + QStringLiteral("/25s");
        const QString fcpxmlText = QStringLiteral(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"
            "<!DOCTYPE fcpxml>\n"
            "<fcpxml version=\"1.10\">\n"
            "    <resources>\n"
            "        <format id=\"r1\" name=\"FFVideoFormat1080p25\" frameDuration=\"1/25s\" width=\"1920\" height=\"1080\"/>\n"
            "        <asset id=\"r2\" name=\"blue.mp4\" start=\"0s\" duration=\"5s\" hasVideo=\"1\"/>\n"
            "    </resources>\n"
            "    <library>\n"
            "        <event name=\"Smoke Event\">\n"
            "            <project name=\"Smoke FCPXML Import\">\n"
            "                <sequence format=\"r1\" duration=\"60s\" tcStart=\"0s\" tcFormat=\"NDF\">\n"
            "                    <spine>\n"
            "                        <gap name=\"Gap\" offset=\"0s\" duration=\"%1\"/>\n"
            "                        <asset-clip ref=\"r2\" offset=\"%1\" name=\"FCPXML Shot\" start=\"0s\" duration=\"1/5s\" format=\"r1\"/>\n"
            "                        <title name=\"Skip Me\" offset=\"%1\" duration=\"1s\"/>\n"
            "                    </spine>\n"
            "                </sequence>\n"
            "            </project>\n"
            "        </event>\n"
            "    </library>\n"
            "</fcpxml>\n").arg(fcStartTime);
        const QString fcpxmlPath = sessionDir + QStringLiteral("/import.fcpxml");
        QFile fcpxmlFile(fcpxmlPath);
        if (fcpxmlFile.open(QIODevice::WriteOnly)) {
            fcpxmlFile.write(fcpxmlText.toUtf8());
            fcpxmlFile.close();
        }
        const QJsonObject importResult = importFcpxmlFile(fcpxmlPath, QStringLiteral("smoke FCPXML import"));
        fcpxmlImportClips = importResult.value(QStringLiteral("clips")).toInt();
        fcpxmlImportSkipped = importResult.value(QStringLiteral("skipped")).toInt();
        const QJsonArray importWarnings = importResult.value(QStringLiteral("warnings")).toArray();
        const QJsonObject importedClip = findClipObject(m_status, QStringLiteral("v1"), QStringLiteral("fcpxml-001"));
        fcpxmlImportOk = importResult.value(QStringLiteral("status")).toString() == QStringLiteral("committed")
            && importResult.value(QStringLiteral("title")).toString() == QStringLiteral("Smoke FCPXML Import")
            && importResult.value(QStringLiteral("fps")).toInt() == 25
            && fcpxmlImportClips == 1 && fcpxmlImportSkipped == 1
            && importResult.value(QStringLiteral("sources_created")).toInt() == 0
            && importResult.value(QStringLiteral("tracks_created")).toInt() == 0
            && importWarnings.size() == 1
            && importWarnings.at(0).toString().contains(QStringLiteral("<title> 'Skip Me'"))
            && importedClip.value(QStringLiteral("source_id")).toString() == QStringLiteral("s-blue")
            && importedClip.value(QStringLiteral("start")).toInt() == fcStart
            && importedClip.value(QStringLiteral("duration")).toInt() == 5
            && importedClip.value(QStringLiteral("source_in")).toInt() == 0
            && importedClip.value(QStringLiteral("label")).toString() == QStringLiteral("FCPXML Shot");
    }
    // ---- Marker edit (text, category, range) + richer screenshot ---------
    addMarkerAtPlayhead();
    const int afterMarkerRev = m_status.value(QStringLiteral("revision")).toInt();
    const QJsonArray markerArray = m_status.value(QStringLiteral("markers")).toArray();
    const QJsonObject markerObj = markerArray.isEmpty() ? QJsonObject() : markerArray.at(0).toObject();
    const int markerFrame = markerObj.value(QStringLiteral("frame")).toInt(-1);
    const QString markerId = markerObj.value(QStringLiteral("id")).toString();
    const QString markerCategory = markerObj.value(QStringLiteral("category")).toString();
    const QString markerColor = markerObj.value(QStringLiteral("color")).toString();
    const int markersAfterAdd = markerArray.size();

    applyMarkerEdit(QStringLiteral("marker-100"), QStringLiteral("Intro"), QStringLiteral("Category 2"), 25);
    const QJsonArray editedMarkers = m_status.value(QStringLiteral("markers")).toArray();
    const QJsonObject editedMarker = editedMarkers.isEmpty() ? QJsonObject() : editedMarkers.at(0).toObject();
    const int markersAfterEdit = editedMarkers.size();
    const QString editedText = editedMarker.value(QStringLiteral("text")).toString();
    const QString editedCategory = editedMarker.value(QStringLiteral("category")).toString();
    const int editedDuration = editedMarker.value(QStringLiteral("duration")).toInt();
    const QString editedColor = editedMarker.value(QStringLiteral("color")).toString();

    // Marker drag-to-move: drag the ruler flag from frame 100 to 150 (typed
    // UpdateMarker on release), verify, then undo back to frame 100.
    const QPoint markerFlagFrom = m_timeline->markerFlagPoint(markerId);
    const int markerDragRow = m_timeline->rowTrackIds().indexOf(QStringLiteral("v1"));
    const QPoint markerFlagTo(m_timeline->pointForFrame(markerDragRow, 150).x(), markerFlagFrom.y());
    dragMouse(m_timeline, markerFlagFrom, markerFlagTo);
    auto markerFrameById = [this](const QString &id) {
        for (const QJsonValue &value : m_status.value(QStringLiteral("markers")).toArray()) {
            const QJsonObject marker = value.toObject();
            if (marker.value(QStringLiteral("id")).toString() == id) {
                return marker.value(QStringLiteral("frame")).toInt(-1);
            }
        }
        return -1;
    };
    const int markerDragFrame = markerFrameById(markerId);
    const int markerDragRevision = m_status.value(QStringLiteral("revision")).toInt();
    undo();
    const int markerDragUndoneFrame = markerFrameById(markerId);
    m_playhead = smokeFrame;
    m_timeline->setPlayhead(smokeFrame);
    updateStatusBar();

    // ---- Slice 9: native title clips (kdenlivetitle, embedded document) ---
    // Add a title at the playhead through the dialog's values, edit it, undo
    // and redo, and prove that a locked track refuses both add and edit.
    m_timeline->setActiveTrack(QStringLiteral("v2"));
    m_playhead = 0;
    m_timeline->setPlayhead(0);
    updateStatusBar();
    const QString titleAddedText = QStringLiteral("Héllo Ω 世界");
    TitleDialog titleDlg(QStringLiteral("Title"), 48, QStringLiteral("#ffffff"), false, this);
    titleDlg.setTitleText(titleAddedText);
    titleDlg.setFontSize(72);
    titleDlg.setColor(QStringLiteral("#FFDC28"));
    const bool titleDialogOk = titleDlg.validate().isEmpty()
        && titleDlg.titleText() == titleAddedText && titleDlg.fontSize() == 72
        && titleDlg.color() == QStringLiteral("#ffdc28");
    TitleDialog badTitleDlg(QStringLiteral(" "), 48, QStringLiteral("#ffffff"), false, this);
    const bool titleDialogRejects = !badTitleDlg.validate().isEmpty();
    const bool titleAdded = applyAddTitle(QStringLiteral("v2"), titleDlg.titleText(),
                                          titleDlg.fontSize(), titleDlg.color());
    const QJsonObject titleSourceAdded = sourceById(QStringLiteral("title-1"));
    const QJsonObject titleAfterAdd = titleSourceAdded.value(QStringLiteral("title")).toObject();
    const QJsonArray titleClips = findTrackObject(m_status, QStringLiteral("v2"))
                                      .value(QStringLiteral("clips")).toArray();
    const int titleClipsAfterAdd = titleClips.size();
    const QJsonObject titleClipFirst = titleClips.isEmpty() ? QJsonObject()
                                                            : titleClips.first().toObject();
    const int titleAddedStart = titleClipFirst.value(QStringLiteral("start")).toInt(-1);
    const int titleAddedDuration = titleClipFirst.value(QStringLiteral("duration")).toInt(-1);
    const bool titleAddOk = titleAdded
        && titleSourceAdded.value(QStringLiteral("service")).toString() == QStringLiteral("kdenlivetitle")
        && titleSourceAdded.value(QStringLiteral("resource")).toString().isEmpty()
        && titleAfterAdd.value(QStringLiteral("text")).toString() == titleAddedText
        && titleAfterAdd.value(QStringLiteral("font_size")).toInt() == 72
        && titleAfterAdd.value(QStringLiteral("color")).toString() == QStringLiteral("#ffdc28")
        && titleClipsAfterAdd == 1 && titleAddedStart == 0 && titleAddedDuration == 75;

    const QString titleEditedText = QStringLiteral("Nuevo título Ω");
    TitleDialog editTitleDlg(titleAddedText, 72, QStringLiteral("#ffdc28"), true, this);
    editTitleDlg.setTitleText(titleEditedText);
    editTitleDlg.setFontSize(96);
    editTitleDlg.setColor(QStringLiteral("#00ff88"));
    const bool titleEdited = applyUpdateTitle(QStringLiteral("title-1"), editTitleDlg.titleText(),
                                              editTitleDlg.fontSize(), editTitleDlg.color());
    const QJsonObject titleAfterEdit = sourceById(QStringLiteral("title-1"))
                                           .value(QStringLiteral("title")).toObject();
    const bool titleEditOk = titleEdited
        && titleAfterEdit.value(QStringLiteral("text")).toString() == titleEditedText
        && titleAfterEdit.value(QStringLiteral("font_size")).toInt() == 96
        && titleAfterEdit.value(QStringLiteral("color")).toString() == QStringLiteral("#00ff88");
    undo();
    const QJsonObject titleAfterUndo = sourceById(QStringLiteral("title-1"))
                                           .value(QStringLiteral("title")).toObject();
    const bool titleUndoOk = titleAfterUndo.value(QStringLiteral("text")).toString() == titleAddedText
        && titleAfterUndo.value(QStringLiteral("font_size")).toInt() == 72
        && titleAfterUndo.value(QStringLiteral("color")).toString() == QStringLiteral("#ffdc28");
    redo();
    const QJsonObject titleAfterRedo = sourceById(QStringLiteral("title-1"))
                                           .value(QStringLiteral("title")).toObject();
    const bool titleRedoOk = titleAfterRedo.value(QStringLiteral("text")).toString() == titleEditedText
        && titleAfterRedo.value(QStringLiteral("font_size")).toInt() == 96;

    // Locked track: both adding and editing a title are refused, model intact.
    const QJsonArray lockOps{QJsonObject{
        {QStringLiteral("op"), QStringLiteral("set_track_state")},
        {QStringLiteral("track_id"), QStringLiteral("v2")},
        {QStringLiteral("locked"), true},
    }};
    QString titleLockError;
    const bool titleLocked = commitOperations(QStringLiteral("lock v2 for title check"), lockOps,
                                              &titleLockError)
        && findTrackObject(m_status, QStringLiteral("v2")).value(QStringLiteral("locked")).toBool();
    QString titleLockedEditError;
    const bool titleLockedEditRefused = !applyUpdateTitle(QStringLiteral("title-1"),
                                                          QStringLiteral("Blocked"), 48,
                                                          QStringLiteral("#ff0000"),
                                                          &titleLockedEditError)
        && titleLockedEditError.contains(QStringLiteral("locked"));
    QString titleLockedAddError;
    const bool titleLockedAddRefused = !applyAddTitle(QStringLiteral("v2"), QStringLiteral("Blocked"),
                                                      48, QStringLiteral("#ff0000"),
                                                      &titleLockedAddError)
        && titleLockedAddError.contains(QStringLiteral("locked"));
    const QJsonObject titleAfterLocked = sourceById(QStringLiteral("title-1"))
                                             .value(QStringLiteral("title")).toObject();
    const bool titleLockedIntact = titleAfterLocked.value(QStringLiteral("text")).toString() == titleEditedText
        && sourceById(QStringLiteral("title-2")).isEmpty();
    QString titleUnlockError;
    commitOperations(QStringLiteral("unlock v2 after title check"),
                     QJsonArray{QJsonObject{
                         {QStringLiteral("op"), QStringLiteral("set_track_state")},
                         {QStringLiteral("track_id"), QStringLiteral("v2")},
                         {QStringLiteral("locked"), false},
                     }},
                     &titleUnlockError);
    m_playhead = smokeFrame;
    m_timeline->setPlayhead(smokeFrame);
    updateStatusBar();

    // ---- Library favorites + keywords (FCP-style metadata) ---------------
    bool libraryDialogOk = false;
    bool libraryDialogRejects = false;
    {
        KeywordsDialog dialog(QStringLiteral("s-blue"), QStringList{QStringLiteral("Interview"),
                                                                    QStringLiteral("B-Roll")},
                              this);
        dialog.setKeywordsText(QStringLiteral("Interview, interview, B-Roll, night"));
        libraryDialogOk = dialog.validate().isEmpty()
            && dialog.keywords()
                == QStringList{QStringLiteral("Interview"), QStringLiteral("B-Roll"),
                               QStringLiteral("night")};
        KeywordsDialog badEmpty(QStringLiteral("s-blue"), QStringList(), this);
        badEmpty.setKeywordsText(QStringLiteral("ok, , bad"));
        KeywordsDialog badLong(QStringLiteral("s-blue"), QStringList(), this);
        badLong.setKeywordsText(QStringLiteral("ok, ") + QString(41, QChar::fromLatin1('x')));
        KeywordsDialog badCount(QStringLiteral("s-blue"), QStringList(), this);
        QStringList many;
        for (int n = 0; n < 33; ++n) {
            many.append(QStringLiteral("tag-%1").arg(n));
        }
        // 33 distinct keywords must fail validation.
        badCount.setKeywordsText(many.join(QStringLiteral(", ")));
        libraryDialogRejects = !badEmpty.validate().isEmpty()
            && !badLong.validate().isEmpty() && !badCount.validate().isEmpty();
    }
    bool libraryFavoriteOk = false;
    bool libraryKeywordsOk = false;
    bool libraryUndoOk = false;
    bool libraryRedoOk = false;
    bool librarySearchOk = false;
    bool libraryFilterOk = false;
    auto rowForSource = [this](const QString &sourceId) {
        for (int row = 0; row < m_bin->count(); ++row) {
            if (m_bin->item(row)->data(Library::RoleSourceId).toString() == sourceId) {
                return row;
            }
        }
        return -1;
    };
    auto visibleSourceCount = [this]() {
        int visible = 0;
        for (int row = 0; row < m_bin->count(); ++row) {
            if (!m_bin->item(row)->isHidden()) {
                ++visible;
            }
        }
        return visible;
    };
    const int blueLibraryRow = rowForSource(QStringLiteral("s-blue"));
    if (blueLibraryRow >= 0) {
        m_bin->setCurrentRow(blueLibraryRow);
        const bool favoriteSet = setSourceFavorite(QStringLiteral("s-blue"), true);
        const bool keywordsSet = setSourceKeywords(QStringLiteral("s-blue"),
                                                   QStringList{QStringLiteral("Interview"),
                                                               QStringLiteral("B-Roll")});
        const QJsonObject metadata = sourceMetadata(QStringLiteral("s-blue"));
        const int blueRowAfter = rowForSource(QStringLiteral("s-blue"));
        const QListWidgetItem *blueItem = blueRowAfter >= 0 ? m_bin->item(blueRowAfter) : nullptr;
        libraryFavoriteOk = favoriteSet && metadata.value(QStringLiteral("favorite")).toBool()
            && blueItem && blueItem->data(Library::RoleFavorite).toBool()
            && blueItem->toolTip().contains(QStringLiteral("Favorite: yes"));
        libraryKeywordsOk = keywordsSet
            && metadata.value(QStringLiteral("keywords_text")).toString()
                == QStringLiteral("Interview, B-Roll")
            && metadata.value(QStringLiteral("keywords")).toArray().size() == 2
            && blueItem
            && blueItem->data(Library::RoleKeywords).toString()
                == QStringLiteral("Interview, B-Roll");
        QString noopError;
        const bool noopRejected = !applySourceMetadata(
            QStringLiteral("s-blue"), true,
            QStringList{QStringLiteral("interview"), QStringLiteral("b-roll")}, &noopError)
            && noopError.contains(QStringLiteral("unchanged"));
        undo();
        const QJsonObject afterUndo = sourceMetadata(QStringLiteral("s-blue"));
        libraryUndoOk = afterUndo.value(QStringLiteral("favorite")).toBool()
            && afterUndo.value(QStringLiteral("keywords")).toArray().isEmpty();
        redo();
        const QJsonObject afterRedo = sourceMetadata(QStringLiteral("s-blue"));
        libraryRedoOk = noopRejected && afterRedo.value(QStringLiteral("favorite")).toBool()
            && afterRedo.value(QStringLiteral("keywords_text")).toString()
                == QStringLiteral("Interview, B-Roll");

        setLibrarySearch(QStringLiteral("b-roll"));
        const int blueSearchRow = rowForSource(QStringLiteral("s-blue"));
        librarySearchOk = blueSearchRow >= 0 && !m_bin->item(blueSearchRow)->isHidden()
            && visibleSourceCount() == 1;
        setLibrarySearch(QStringLiteral("interview B-ROLL"));
        librarySearchOk = librarySearchOk && blueSearchRow >= 0
            && !m_bin->item(blueSearchRow)->isHidden() && visibleSourceCount() == 1;
        setLibrarySearch(QString());
        const int totalSources = m_bin->count();
        setLibraryFavoritesOnly(true);
        const bool favoritesBlueVisible = blueSearchRow >= 0
            && !m_bin->item(blueSearchRow)->isHidden();
        const bool favoritesOnlyBlue = visibleSourceCount() == 1 && libraryFavoritesOnly();
        setLibraryFavoritesOnly(false);
        libraryFilterOk = favoritesBlueVisible && favoritesOnlyBlue && visibleSourceCount() == totalSources
            && !libraryFavoritesOnly();
        const int blueRestoreRow = rowForSource(QStringLiteral("s-blue"));
        if (blueRestoreRow >= 0) {
            m_bin->setCurrentRow(blueRestoreRow);
        }
    }

    // ---- Media import + waveform (import.wav is written by smoke.ps1) ----
    const QString importPath = QDir(m_session.sessionDir()).filePath(QStringLiteral("import.wav"));
    const QString importId = importMediaFile(importPath);
    int importLength = 0;
    for (const QJsonValue &value : m_status.value(QStringLiteral("sources")).toArray()) {
        const QJsonObject source = value.toObject();
        if (source.value(QStringLiteral("id")).toString() == importId) {
            importLength = source.value(QStringLiteral("length")).toInt(0);
            break;
        }
    }
    int waveformClips = 0;
    int waveformPeaks = 0;
    int waveformClipsAfterUndo = -1;
    if (!importId.isEmpty()) {
        const int waveDuration = qMax(1, qMin(importLength > 0 ? importLength : 25, 25));
        QJsonArray waveOps;
        waveOps.append(QJsonObject{
            {QStringLiteral("op"), QStringLiteral("add_clip")},
            {QStringLiteral("track_id"), QStringLiteral("a1")},
            {QStringLiteral("clip"), QJsonObject{
                {QStringLiteral("id"), QStringLiteral("smoke-wave")},
                {QStringLiteral("source_id"), importId},
                {QStringLiteral("resource"), QJsonValue::Null},
                {QStringLiteral("start"), 0},
                {QStringLiteral("duration"), waveDuration},
                {QStringLiteral("source_in"), 0},
                {QStringLiteral("speed"), 1.0},
                {QStringLiteral("effects"), QJsonArray()},
                {QStringLiteral("label"), QJsonValue::Null},
                {QStringLiteral("color"), QJsonValue::Null},
            }},
        });
        QString error;
        if (commitOperations(QStringLiteral("place wave"), waveOps, &error)) {
            m_timeline->setActiveTrack(QStringLiteral("a1"));
            m_playhead = smokeFrame;
            m_timeline->setPlayhead(smokeFrame);
            selectClipAt(smokeFrame);
            updateStatusBar();
        }
        waveformClips = m_timeline->waveformClipCount();
        waveformPeaks = m_timeline->waveformPeakCount(importId);
    }

    // Single viewer: one panel with a Source/Project toggle replaces the old
    // side-by-side viewers. Source shows the In/Out strip, Project hides it,
    // and a focused Library row brings Source forward while the timeline
    // brings Project back.
    bool singleViewerOk = false;
    if (m_viewerStack && m_btnViewerSource && m_btnViewerProject) {
        QWidget *sourceControls = findChild<QWidget *>(QStringLiteral("sourceControls"));
        const bool noSplitter = findChild<QSplitter *>(QStringLiteral("viewerSplitter")) == nullptr
            && findChildren<QWidget *>(QStringLiteral("viewerPanel")).size() == 1;
        setViewerMode(true);
        const bool sourceShown = m_viewerStack->currentIndex() == 0
            && m_btnViewerSource->isChecked() && !m_btnViewerProject->isChecked()
            && m_sourcePreview->isVisible() && !m_preview->isVisible()
            && sourceControls && sourceControls->isVisible()
            && m_viewerSourceDoc && m_viewerSourceDoc->isVisible()
            && m_viewerProjectDoc && !m_viewerProjectDoc->isVisible();
        setViewerMode(false);
        const bool projectShown = m_viewerStack->currentIndex() == 1
            && m_btnViewerProject->isChecked() && !m_btnViewerSource->isChecked()
            && m_preview->isVisible() && !m_sourcePreview->isVisible()
            && sourceControls && !sourceControls->isVisible()
            && m_viewerProjectDoc && m_viewerProjectDoc->isVisible()
            && m_viewerSourceDoc && !m_viewerSourceDoc->isVisible();
        const int savedRow = m_bin->currentRow();
        const int otherRow = savedRow == 0 ? (m_bin->count() > 1 ? 1 : -1) : 0;
        bool binRowSwitches = false;
        if (otherRow >= 0) {
            m_bin->setCurrentRow(otherRow);
            binRowSwitches = m_sourceViewerShown && m_viewerStack->currentIndex() == 0;
            m_bin->setCurrentRow(savedRow);
        }
        m_timeline->setFocus();
        setViewerMode(false);
        singleViewerOk = noSplitter && sourceShown && projectShown && binRowSwitches;
    }

    loadPreview(smokeFrame);
    QApplication::processEvents();
    m_preview->repaint();
    m_timeline->repaint();
    statusBar()->repaint();
    QApplication::processEvents();
    const bool saved = grab().save(screenshotPath);

    if (!importId.isEmpty()) {
        undo();
        undo();
        waveformClipsAfterUndo = m_timeline->waveformClipCount();
        m_playhead = smokeFrame;
        m_timeline->setPlayhead(smokeFrame);
        selectClipAt(smokeFrame);
        updateStatusBar();
    }

    removeMarkerAtPlayhead();
    const int afterMarkerRemoveRev = m_status.value(QStringLiteral("revision")).toInt();
    const int markersAfterRemove = m_status.value(QStringLiteral("markers")).toArray().size();
    applyRemoveEffect(QStringLiteral("v1"), QStringLiteral("c2-2"), 0);
    const int effectsAfterRemove = findClipObject(m_status, QStringLiteral("v1"), QStringLiteral("c2-2"))
                                       .value(QStringLiteral("effects")).toArray().size();

    const int historyRows = m_historyList->count();
    const int journalEntries = m_status.value(QStringLiteral("journal_entries")).toInt();
    const bool historySynced = historyRows == journalEntries;

    // ---- Autosave: first snapshot writes, an immediate second is a no-op ----
    const bool autosaveFirst = autosaveNow();
    const bool autosaveSecond = autosaveNow();
    const int autosaveRevision = m_lastAutosaveRevision;
    const bool autosaveFile = QFileInfo::exists(
        QDir(m_session.sessionDir()).filePath(QStringLiteral("autosave.kdenlive")));
    const bool autosaveMeta = QFileInfo::exists(
        QDir(m_session.sessionDir()).filePath(QStringLiteral("autosave.json")));

    // ---- Shell 2.0: named snapshots — create, list, restore as a new copy --
    const int snapDuration = m_status.value(QStringLiteral("duration_frames")).toInt();
    const QString snapSessionDir = m_session.sessionDir();
    QString snapError;
    const bool snapshotCreated = createSnapshot(QStringLiteral("smoke-v1"),
                                                QStringLiteral("shell smoke"), &snapError);
    QString snapshotId;
    QString snapshotPath;
    for (const QJsonValue &value : m_snapshots) {
        const QJsonObject snap = value.toObject();
        if (snap.value(QStringLiteral("name")).toString() == QStringLiteral("smoke-v1")) {
            snapshotId = snap.value(QStringLiteral("id")).toString();
            snapshotPath = snap.value(QStringLiteral("path")).toString();
        }
    }
    const bool snapshotListed = !snapshotId.isEmpty() && !snapshotPath.isEmpty()
        && QFileInfo::exists(snapshotPath) && m_snapshotsList->count() >= 1;
    const bool snapshotRestored = !snapshotId.isEmpty()
        && restoreSnapshot(snapshotId, &snapError)
        && m_session.sessionDir() != snapSessionDir
        && m_status.value(QStringLiteral("duration_frames")).toInt() == snapDuration
        && QFileInfo::exists(QDir(m_session.sessionDir()).filePath(QStringLiteral("session.json")));

    // The title written before the snapshot survives save/reopen in the
    // restored copy: same source, Unicode text, size and colour intact.
    const QJsonObject titleReopenedSource = sourceById(QStringLiteral("title-1"));
    const QJsonObject titleReopened = titleReopenedSource.value(QStringLiteral("title")).toObject();
    const QJsonObject libraryReopenedMeta = sourceMetadata(QStringLiteral("s-blue"));
    const bool libraryReopenedOk = libraryReopenedMeta.value(QStringLiteral("favorite")).toBool()
        && libraryReopenedMeta.value(QStringLiteral("keywords_text")).toString()
            == QStringLiteral("Interview, B-Roll");
    const bool titleReopenedOk = titleReopenedSource.value(QStringLiteral("service")).toString()
            == QStringLiteral("kdenlivetitle")
        && titleReopenedSource.value(QStringLiteral("resource")).toString().isEmpty()
        && titleReopened.value(QStringLiteral("text")).toString() == titleEditedText
        && titleReopened.value(QStringLiteral("font_size")).toInt() == 96
        && titleReopened.value(QStringLiteral("color")).toString() == QStringLiteral("#00ff88")
        && findTrackObject(m_status, QStringLiteral("v2"))
               .value(QStringLiteral("clips")).toArray().size() == 1
        && m_bin->count() >= 1;

    // ---- Slice 8: proxies, render presets, render queue, real playback ----
    // s-blue is a real 5-frame MP4 added by smoke.ps1; s2 is a generator and
    // must never be offered a proxy.
    const QJsonObject proxiesBefore = fetchProxies();
    bool blueCandidateBefore = false;
    bool generatorExcluded = true;
    for (const QJsonValue &value : proxiesBefore.value(QStringLiteral("sources")).toArray()) {
        const QJsonObject source = value.toObject();
        const QString id = source.value(QStringLiteral("source_id")).toString();
        if (id == QLatin1String("s-blue")) {
            blueCandidateBefore = source.value(QStringLiteral("candidate")).toBool()
                && !source.value(QStringLiteral("proxy_ready")).toBool();
        }
        if (id == QLatin1String("s2") && (source.value(QStringLiteral("candidate")).toBool()
                                          || source.value(QStringLiteral("proxy_ready")).toBool())) {
            generatorExcluded = false;
        }
    }
    const int proxyMissingBefore = proxiesBefore.value(QStringLiteral("missing")).toInt();
    const int proxiesBuilt = generateProxies();
    const QJsonObject proxiesAfter = fetchProxies();
    const int proxyReadyAfter = proxiesAfter.value(QStringLiteral("ready")).toInt();
    const int proxyMissingAfter = proxiesAfter.value(QStringLiteral("missing")).toInt();
    const int proxiesBuiltAgain = generateProxies();
    QString blueProxyState;
    bool blueProxyFile = false;
    QString blueProxyPath;
    QString blueOriginalPath;
    for (int row = 0; row < m_bin->count(); ++row) {
        if (m_bin->item(row)->data(Library::RoleSourceId).toString() == QLatin1String("s-blue")) {
            blueProxyState = m_bin->item(row)->data(Library::RoleProxy).toString();
        }
    }
    for (const QJsonValue &value : proxiesAfter.value(QStringLiteral("sources")).toArray()) {
        const QJsonObject source = value.toObject();
        if (source.value(QStringLiteral("source_id")).toString() == QLatin1String("s-blue")) {
            blueProxyPath = source.value(QStringLiteral("proxy")).toObject()
                                .value(QStringLiteral("proxy")).toString();
            blueOriginalPath = source.value(QStringLiteral("original")).toString();
            blueProxyFile = !blueProxyPath.isEmpty() && QFileInfo::exists(blueProxyPath);
        }
    }

    // Proxy freshness and per-source controls: touching the source media's
    // mtime marks the proxy stale (media.proxies and the Library chip), the
    // library-wide build refreshes it, and Delete Proxy removes its files
    // while keeping the original. Then rebuild so later playback uses it.
    bool staleDetected = false;
    bool staleChip = false;
    bool staleRebuilt = false;
    bool proxyDeleted = false;
    bool proxyDeleteFileGone = false;
    bool proxyDeleteOriginalKept = false;
    bool proxyDeleteCandidateAgain = false;
    bool proxyRebuiltAfterDelete = false;
    if (!blueOriginalPath.isEmpty() && QFileInfo::exists(blueOriginalPath)) {
        QFile touch(blueOriginalPath);
        if (touch.open(QIODevice::ReadWrite)) {
            touch.setFileTime(QDateTime::currentDateTime().addSecs(120),
                              QFileDevice::FileModificationTime);
            touch.close();
        }
        const QJsonObject staleInfo = fetchProxies();
        staleDetected = staleInfo.value(QStringLiteral("stale")).toInt() == 1
            && staleInfo.value(QStringLiteral("ready")).toInt() == 0;
        refreshBin(QStringLiteral("s-blue"));
        for (int row = 0; row < m_bin->count(); ++row) {
            if (m_bin->item(row)->data(Library::RoleSourceId).toString()
                == QLatin1String("s-blue")) {
                staleChip = m_bin->item(row)->data(Library::RoleProxy).toString()
                    == QLatin1String("stale");
            }
        }
        const int staleBuilt = generateProxies();
        const QJsonObject rebuiltInfo = fetchProxies();
        staleRebuilt = staleBuilt == 1 && rebuiltInfo.value(QStringLiteral("ready")).toInt() == 1
            && rebuiltInfo.value(QStringLiteral("stale")).toInt() == 0;

        QString error;
        const QJsonObject deleted = deleteProxyForSource(QStringLiteral("s-blue"), &error);
        proxyDeleted = !deleted.isEmpty() && deleted.value(QStringLiteral("deleted")).toBool()
            && deleted.value(QStringLiteral("removed_records")).toInt() == 1;
        proxyDeleteFileGone = !QFileInfo::exists(blueProxyPath);
        proxyDeleteOriginalKept = QFileInfo::exists(blueOriginalPath);
        refreshBin(QStringLiteral("s-blue"));
        for (int row = 0; row < m_bin->count(); ++row) {
            if (m_bin->item(row)->data(Library::RoleSourceId).toString()
                == QLatin1String("s-blue")) {
                proxyDeleteCandidateAgain =
                    m_bin->item(row)->data(Library::RoleProxy).toString()
                    == QLatin1String("candidate");
            }
        }
        const QJsonObject afterDelete = fetchProxies();
        proxyDeleteFileGone = proxyDeleteFileGone
            && afterDelete.value(QStringLiteral("missing")).toInt() == 1
            && afterDelete.value(QStringLiteral("ready")).toInt() == 0;
        const QJsonObject rebuilt = buildProxyForSource(QStringLiteral("s-blue"), &error);
        proxyRebuiltAfterDelete = !rebuilt.isEmpty() && QFileInfo::exists(blueProxyPath);
        refreshBin(QStringLiteral("s-blue"));
    }

    toggleProxiesFromAction(false);
    const bool proxiesToggledOff = !proxiesEnabled();
    toggleProxiesFromAction(true);
    const bool proxiesToggledOn = proxiesEnabled();

    // Export presets (from the host) and the render dialog's preset/format UI.
    const RpcReply presetsReply = m_session.rpc().call(QStringLiteral("render.presets"));
    const QJsonArray presetArray = presetsReply.ok
        ? presetsReply.result.toObject().value(QStringLiteral("presets")).toArray()
        : QJsonArray();
    bool presetDraft = false;
    bool presetPng = false;
    for (const QJsonValue &value : presetArray) {
        const QString id = value.toObject().value(QStringLiteral("id")).toString();
        if (id == QLatin1String("mp4_h264_draft")) {
            presetDraft = true;
        }
        if (id == QLatin1String("png_sequence")) {
            presetPng = true;
        }
    }
    const QString seqDir = QDir(m_session.sessionDir()).filePath(QStringLiteral("smoke-frames"));
    QDir().mkpath(seqDir);
    const QString seqOut = QDir(seqDir).filePath(QStringLiteral("frame-%05d.png"));
    const int smokeDuration = m_status.value(QStringLiteral("duration_frames")).toInt();
    RenderDialog seqDlg(seqOut, smokeDuration, false, 0, 0, 100, this, presetArray);
    seqDlg.setFormat(QStringLiteral("png_sequence"));
    seqDlg.setOutputPath(seqOut);
    seqDlg.setEnqueue(true);
    const QJsonObject seqDlgParams = seqDlg.params();
    const bool dialogSequence = seqDlg.method() == QStringLiteral("render.enqueue")
        && seqDlgParams.value(QStringLiteral("format")).toString() == QStringLiteral("png_sequence")
        && seqDlgParams.value(QStringLiteral("no_audio")).toBool()
        && seqDlg.validate().isEmpty();
    RenderDialog badSeqDlg(seqOut, smokeDuration, false, 0, 0, 100, this, presetArray);
    badSeqDlg.setFormat(QStringLiteral("png_sequence"));
    badSeqDlg.setOutputPath(QDir(seqDir).filePath(QStringLiteral("plain.png")));
    const bool dialogSequenceRejectsPlain = !badSeqDlg.validate().isEmpty();
    RenderDialog presetDlg(seqOut, smokeDuration, false, 0, 0, 100, this, presetArray);
    presetDlg.setPresetId(QStringLiteral("mp4_h264_draft"));
    const QJsonObject presetDlgParams = presetDlg.params();
    const bool dialogPreset = presetDlgParams.value(QStringLiteral("preset_id")).toString()
            == QLatin1String("mp4_h264_draft")
        && presetDlgParams.value(QStringLiteral("preset")).toString() == QStringLiteral("ultrafast")
        && presetDlgParams.value(QStringLiteral("crf")).toInt() == 30
        && presetDlg.format() == QStringLiteral("mp4");

    // Queue: enqueue a 2-frame PNG sequence, watch the list, run the queue
    // through the worker process (IPC back into the shell's serve child).
    const QJsonObject firstEnqueue = enqueueRenderJob(QJsonObject{
        {QStringLiteral("out"), seqOut},
        {QStringLiteral("start"), 0},
        {QStringLiteral("frames"), 2},
        {QStringLiteral("format"), QStringLiteral("png_sequence")},
        {QStringLiteral("no_audio"), true},
        {QStringLiteral("label"), QStringLiteral("smoke-png")},
    });
    const QJsonObject firstJob = firstEnqueue.value(QStringLiteral("job")).toObject();
    const QString firstJobId = firstJob.value(QStringLiteral("id")).toString();
    const bool enqueueStatus = firstEnqueue.value(QStringLiteral("status")).toString()
        == QStringLiteral("queued");
    // The queued job records the project revision and an immutable snapshot
    // file in the session directory (the render worker reads that snapshot).
    const int firstJobRevision = firstJob.value(QStringLiteral("revision")).toInt(-1);
    const QString firstJobSnapshot = firstJob.value(QStringLiteral("snapshot")).toString();
    const QString firstJobSnapshotPath =
        QDir(m_session.sessionDir()).filePath(firstJobSnapshot);
    const bool queueSnapshotWritten = !firstJobSnapshot.isEmpty()
        && QFileInfo::exists(firstJobSnapshotPath)
        && QFileInfo(firstJobSnapshotPath).size() > 0;
    refreshQueue();
    const int queuedBeforeRun = m_queueState.value(QStringLiteral("counts")).toObject()
                                    .value(QStringLiteral("queued")).toInt();
    const int queueListBeforeRun = m_queueList->count();
    bool queueListRevision = false;
    for (int row = 0; row < m_queueList->count(); ++row) {
        if (m_queueList->item(row)->data(Qt::UserRole).toString() == firstJobId) {
            queueListRevision = m_queueList->item(row)->text().contains(
                QStringLiteral("rev %1").arg(firstJobRevision));
        }
    }
    QString workerOutput;
    const bool workerOk = runQueueSync(&workerOutput);
    const QJsonObject queueAfterRun = m_queueState;
    const QJsonObject countsAfterRun = queueAfterRun.value(QStringLiteral("counts")).toObject();
    const int completedAfterRun = countsAfterRun.value(QStringLiteral("completed")).toInt();
    const int failedAfterRun = countsAfterRun.value(QStringLiteral("failed")).toInt();
    int firstJobOutputs = 0;
    int firstJobRenderedRevision = -1;
    for (const QJsonValue &value : queueAfterRun.value(QStringLiteral("jobs")).toArray()) {
        const QJsonObject job = value.toObject();
        if (job.value(QStringLiteral("id")).toString() == firstJobId) {
            firstJobOutputs = job.value(QStringLiteral("result")).toObject()
                                  .value(QStringLiteral("outputs")).toInt();
            firstJobRenderedRevision = job.value(QStringLiteral("result")).toObject()
                                           .value(QStringLiteral("revision")).toInt(-1);
        }
    }
    const bool queueRevisionOk = firstJobRevision >= 0
        && firstJobRenderedRevision == firstJobRevision;
    const int sequenceFiles = QDir(seqDir).entryList({QStringLiteral("*.png")}, QDir::Files).size();
    const bool sequenceStartsAtOne = QFileInfo::exists(
        QDir(seqDir).filePath(QStringLiteral("frame-00001.png")));

    // Cancel: enqueue a second job and cancel it from the queue list.
    const QString cancelOut = QDir(m_session.sessionDir()).filePath(QStringLiteral("smoke-cancel.mp4"));
    const QJsonObject secondEnqueue = enqueueRenderJob(QJsonObject{
        {QStringLiteral("out"), cancelOut},
        {QStringLiteral("start"), 0},
        {QStringLiteral("frames"), 1},
        {QStringLiteral("label"), QStringLiteral("smoke-cancel")},
    });
    const QString secondJobId = secondEnqueue.value(QStringLiteral("job")).toObject()
                                    .value(QStringLiteral("id")).toString();
    bool cancelSelected = false;
    for (int row = 0; row < m_queueList->count(); ++row) {
        if (m_queueList->item(row)->data(Qt::UserRole).toString() == secondJobId) {
            m_queueList->setCurrentRow(row);
            cancelSelectedQueueJob();
            cancelSelected = true;
            break;
        }
    }
    const QJsonObject countsAfterCancel = m_queueState.value(QStringLiteral("counts")).toObject();
    const bool cancelledOnce = cancelSelected
        && countsAfterCancel.value(QStringLiteral("cancelled")).toInt() == 1
        && countsAfterCancel.value(QStringLiteral("queued")).toInt() == 0;
    // `render.status` reports one job by id (and the full queue without).
    const RpcReply statusOneReply = m_session.rpc().call(
        QStringLiteral("render.status"), QJsonObject{{QStringLiteral("id"), secondJobId}});
    const QJsonObject statusOneJob =
        statusOneReply.result.toObject().value(QStringLiteral("job")).toObject();
    const RpcReply statusAllReply =
        m_session.rpc().call(QStringLiteral("render.status"));
    const QJsonObject statusAll = statusAllReply.result.toObject();
    const bool queueStatusOk = statusOneReply.ok && statusAllReply.ok
        && statusOneJob.value(QStringLiteral("id")).toString() == secondJobId
        && statusOneJob.value(QStringLiteral("status")).toString() == QStringLiteral("cancelled")
        && statusAll.value(QStringLiteral("jobs")).toArray().size() >= 2
        && statusAll.value(QStringLiteral("counts")).toObject()
                   .value(QStringLiteral("cancelled")).toInt() == 1;

    // QoL: a finished queue reports through a toast with Open Folder and an
    // accessible alert, and a running job shows its progress in the title.
    const bool queueToastOk = m_toast && m_toastTitle && m_toastDetail && m_toastAction
        && m_toastTitle->text() == QStringLiteral("Render complete")
        && m_toastDetail->text().contains(QStringLiteral("1 completed"))
        && m_toastAction->text() == QStringLiteral("Open Folder")
        && !m_toastAction->isHidden()
        && !m_toastActionFolder.isEmpty() && QDir(m_toastActionFolder).exists()
        && m_toast->accessibleName().contains(QStringLiteral("Render complete"));
    bool titleRenderOk = false;
    {
        const QJsonObject savedQueueState = m_queueState;
        QJsonObject fakeState = savedQueueState;
        QJsonArray fakeJobs = fakeState.value(QStringLiteral("jobs")).toArray();
        if (!fakeJobs.isEmpty()) {
            QJsonObject running = fakeJobs.at(0).toObject();
            running.insert(QStringLiteral("status"), QStringLiteral("running"));
            running.insert(QStringLiteral("progress"),
                           QJsonObject{{QStringLiteral("percent"), 42}});
            fakeJobs[0] = running;
            fakeState.insert(QStringLiteral("jobs"), fakeJobs);
            m_queueState = fakeState;
            updateWindowTitle();
            titleRenderOk = windowTitle().contains(QStringLiteral("wide.video"))
                && windowTitle().contains(QStringLiteral("Rendering 42%"));
            m_queueState = savedQueueState;
            updateWindowTitle();
            titleRenderOk = titleRenderOk
                && !windowTitle().contains(QStringLiteral("Rendering"));
        }
    }

    // QoL batch F: queued jobs can be duplicated, reordered and edited; a
    // finished job offers Open Output, Reveal and Copy Path; the render dialog
    // estimates output size against free disk space and blocks a short disk.
    bool queueDupOk = false;
    bool queueReorderOk = false;
    bool queueEditDialogOk = false;
    bool queueUpdateOk = false;
    bool queueButtonStateOk = false;
    bool queueOpenRevealOk = false;
    bool queueCopyPathOk = false;
    bool renderEstimateOk = false;
    bool renderSettingOk = false;
    const QString editDir =
        QDir(m_session.sessionDir()).filePath(QStringLiteral("smoke-queue-edit"));
    QDir().mkpath(editDir);
    const QString qaOut = QDir(editDir).filePath(QStringLiteral("job-a-%05d.png"));
    const QString qbOut = QDir(editDir).filePath(QStringLiteral("job-b-%05d.png"));
    const QJsonObject qaEnqueue = enqueueRenderJob(QJsonObject{
        {QStringLiteral("out"), qaOut},
        {QStringLiteral("start"), 0},
        {QStringLiteral("frames"), 1},
        {QStringLiteral("format"), QStringLiteral("png_sequence")},
        {QStringLiteral("no_audio"), true},
        {QStringLiteral("label"), QStringLiteral("queue-a")},
    });
    const QJsonObject qbEnqueue = enqueueRenderJob(QJsonObject{
        {QStringLiteral("out"), qbOut},
        {QStringLiteral("start"), 0},
        {QStringLiteral("frames"), 1},
        {QStringLiteral("format"), QStringLiteral("png_sequence")},
        {QStringLiteral("no_audio"), true},
        {QStringLiteral("label"), QStringLiteral("queue-b")},
    });
    const QString qaId = qaEnqueue.value(QStringLiteral("job")).toObject()
                             .value(QStringLiteral("id")).toString();
    const QString qbId = qbEnqueue.value(QStringLiteral("job")).toObject()
                             .value(QStringLiteral("id")).toString();
    refreshQueue();
    const auto queueOrder = [this]() {
        QStringList ids;
        for (const QJsonValue &value : m_queueState.value(QStringLiteral("jobs")).toArray()) {
            ids << value.toObject().value(QStringLiteral("id")).toString();
        }
        return ids;
    };
    const QStringList orderBefore = queueOrder();
    if (!qaId.isEmpty() && !qbId.isEmpty()) {
        const bool buttonsQueued = selectQueueJob(qaId) && m_btnEditQueue->isEnabled()
            && m_btnDuplicateQueue->isEnabled() && !m_btnQueueUp->isEnabled()
            && m_btnQueueDown->isEnabled() && !m_btnOpenQueue->isEnabled()
            && m_btnRevealQueue->isEnabled() && m_btnCopyQueue->isEnabled();
        duplicateSelectedQueueJob();
        const QStringList orderAfterDup = queueOrder();
        const QJsonObject dupJob = selectedQueueJob();
        const QString dupId = dupJob.value(QStringLiteral("id")).toString();
        queueDupOk = buttonsQueued && orderAfterDup.size() == orderBefore.size() + 1
            && !orderBefore.contains(dupId) && orderAfterDup.last() == dupId
            && dupJob.value(QStringLiteral("label")).toString()
                   == QStringLiteral("queue-a (copy)")
            && dupJob.value(QStringLiteral("format")).toString()
                   == QStringLiteral("png_sequence")
            && dupJob.value(QStringLiteral("out")).toString() != qaOut
            && !dupJob.value(QStringLiteral("snapshot")).toString().isEmpty();
        if (!dupId.isEmpty()) {
            const int dupIndex = orderAfterDup.indexOf(dupId);
            moveSelectedQueueJob(-1);
            const QStringList orderUp = queueOrder();
            const bool upOk = orderUp.indexOf(dupId) == dupIndex - 1
                && selectedQueueJob().value(QStringLiteral("id")).toString() == dupId;
            moveSelectedQueueJob(1);
            const QStringList orderDown = queueOrder();
            queueReorderOk = upOk && orderDown == orderAfterDup
                && selectedQueueJob().value(QStringLiteral("id")).toString() == dupId;

            // Edit dialog in update mode: fills from the queued job's params
            // and produces render.update with the changed output.
            const QString editedOut = QDir(editDir).filePath(QStringLiteral("edited-%05d.png"));
            QJsonObject seed = dupJob.value(QStringLiteral("params")).toObject();
            seed.insert(QStringLiteral("out"), dupJob.value(QStringLiteral("out")).toString());
            seed.insert(QStringLiteral("start"), dupJob.value(QStringLiteral("start")).toInt());
            seed.insert(QStringLiteral("frames"), dupJob.value(QStringLiteral("frames")).toInt());
            seed.insert(QStringLiteral("format"), QStringLiteral("png_sequence"));
            seed.insert(QStringLiteral("no_audio"), true);
            RenderDialog editDlg(QString(), smokeDuration, false, 0, 0, 100, this, presetArray, seed);
            editDlg.setEditMode(true);
            editDlg.setEstimateProfile(25, 1920, 1080);
            editDlg.setFreeSpaceOverride(1LL << 40);
            editDlg.setOutputPath(editedOut);
            const QJsonObject editedParams = editDlg.params();
            queueEditDialogOk = editDlg.method() == QStringLiteral("render.update")
                && editDlg.editMode() && editDlg.validate().isEmpty()
                && editedParams.value(QStringLiteral("out")).toString() == editedOut
                && editedParams.value(QStringLiteral("frames")).toInt() == 1
                && editedParams.value(QStringLiteral("format")).toString()
                       == QStringLiteral("png_sequence");
            QJsonObject update = editedParams;
            update.insert(QStringLiteral("id"), dupId);
            const RpcReply updateReply = m_session.rpc().call(
                QStringLiteral("render.update"), update);
            const QJsonObject updatedJob = updateReply.result.toObject()
                                               .value(QStringLiteral("job")).toObject();
            refreshQueue();
            const QString cleanEditedOut = QDir::cleanPath(editedOut);
            queueUpdateOk = updateReply.ok
                && updateReply.result.toObject().value(QStringLiteral("status")).toString()
                       == QStringLiteral("queued")
                && updatedJob.value(QStringLiteral("id")).toString() == dupId
                && QDir::cleanPath(updatedJob.value(QStringLiteral("out")).toString())
                       == cleanEditedOut
                && updatedJob.value(QStringLiteral("frames")).toInt() == 1
                && updatedJob.value(QStringLiteral("revision")).toInt() >= 0
                && queueOrder() == orderAfterDup
                && QDir::cleanPath(selectedQueueJob().value(QStringLiteral("out")).toString())
                       == cleanEditedOut;

            // Finished job actions: Copy Path, Open Output (sequence folder in
            // smoke mode) and Reveal Output, with buttons following selection.
            const bool completedSelected = selectQueueJob(firstJobId);
            queueButtonStateOk = completedSelected && m_btnOpenQueue->isEnabled()
                && m_btnRevealQueue->isEnabled() && m_btnCopyQueue->isEnabled()
                && !m_btnEditQueue->isEnabled() && !m_btnDuplicateQueue->isEnabled()
                && !m_btnQueueUp->isEnabled() && !m_btnQueueDown->isEnabled();
            copySelectedQueueOutputPath();
            queueCopyPathOk = statusBar()->currentMessage().contains(
                QStringLiteral("Copied output path:"))
                && QApplication::clipboard()
                && QApplication::clipboard()->text() == seqOut;
            openSelectedQueueOutput();
            const QString openMessage = statusBar()->currentMessage();
            revealSelectedQueueOutput();
            const QString revealMessage = statusBar()->currentMessage();
            queueOpenRevealOk = openMessage.contains(QStringLiteral("Open Output:"))
                && revealMessage.contains(QStringLiteral("Reveal Output:"));
        }

        // Clean the three queued jobs out so later smoke steps start empty.
        for (const QString &id : QStringList{qaId, qbId, dupJob.value(QStringLiteral("id")).toString()}) {
            if (selectQueueJob(id)) {
                cancelSelectedQueueJob();
            }
        }
        refreshQueue();
    }

    // Render size estimate: shown against free space, Start blocked when short.
    {
        RenderDialog estDlg(QDir(editDir).filePath(QStringLiteral("estimate.mp4")),
                            smokeDuration, false, 0, 0, 100, this, presetArray);
        estDlg.setEstimateProfile(25, 1920, 1080);
        estDlg.setRangeIndex(0);
        auto *estLabel = estDlg.findChild<QLabel *>(QStringLiteral("renderSizeEstimate"));
        auto *estError = estDlg.findChild<QLabel *>(QStringLiteral("renderError"));
        auto *estButtons = estDlg.findChild<QDialogButtonBox *>();
        QPushButton *estOk = estButtons ? estButtons->button(QDialogButtonBox::Ok) : nullptr;
        estDlg.setFreeSpaceOverride(1LL << 40);
        const qint64 estBytes = estDlg.estimateBytes();
        const bool plenty = estBytes > 0 && estDlg.validate().isEmpty()
            && estOk && estOk->isEnabled()
            && estLabel && estLabel->text().contains(QStringLiteral("Estimated output:"))
            && estLabel->text().contains(QStringLiteral("free"));
        estDlg.setFreeSpaceOverride(estBytes > 0 ? estBytes - 1 : 0);
        const QString shortError = estDlg.validate();
        const bool shortDisk = shortError.contains(QStringLiteral("not enough disk space"))
            && estError && estError->isVisibleTo(&estDlg)
            && estLabel && estLabel->text().contains(QStringLiteral("not enough space"))
            && estOk && !estOk->isEnabled();
        estDlg.setFreeSpaceOverride(estBytes > 0 ? estBytes * 2 : (1LL << 40));
        renderEstimateOk = plenty && shortDisk && estDlg.validate().isEmpty()
            && estError && !estError->isVisibleTo(&estDlg) && estOk && estOk->isEnabled();
    }

    // Per-project render preset and folder win over the global last choice.
    {
        QSettings settings;
        const bool hadPreset = settings.contains(QStringLiteral("render/lastPreset"));
        const bool hadFolder = settings.contains(QStringLiteral("render/lastFolder"));
        const QVariant oldPreset = settings.value(QStringLiteral("render/lastPreset"));
        const QVariant oldFolder = settings.value(QStringLiteral("render/lastFolder"));
        const QString presetFolder =
            QDir(m_session.sessionDir()).filePath(QStringLiteral("smoke-render-preset"));
        QDir().mkpath(presetFolder);
        rememberRenderParams(QJsonObject{
            {QStringLiteral("out"), QDir(presetFolder).filePath(QStringLiteral("clip.mp4"))},
            {QStringLiteral("preset_id"), QStringLiteral("mp4_h264_draft")},
            {QStringLiteral("start"), 0},
            {QStringLiteral("frames"), 1},
        });
        settings.setValue(QStringLiteral("render/lastPreset"), QStringLiteral("smoke-global-preset"));
        settings.setValue(QStringLiteral("render/lastFolder"), QStringLiteral("C:/smoke-global-folder"));
        settings.sync();
        renderSettingOk =
            renderSetting(QStringLiteral("preset")) == QStringLiteral("mp4_h264_draft")
            && QDir::cleanPath(renderSetting(QStringLiteral("folder")))
                   == QDir::cleanPath(presetFolder);
        const QString hash = QString::fromLatin1(QCryptographicHash::hash(
            QDir(m_session.sessionDir()).absolutePath().toUtf8(), QCryptographicHash::Sha1).toHex());
        settings.remove(QStringLiteral("render/projects/%1").arg(hash));
        if (hadPreset) {
            settings.setValue(QStringLiteral("render/lastPreset"), oldPreset);
        } else {
            settings.remove(QStringLiteral("render/lastPreset"));
        }
        if (hadFolder) {
            settings.setValue(QStringLiteral("render/lastFolder"), oldFolder);
        } else {
            settings.remove(QStringLiteral("render/lastFolder"));
        }
        settings.sync();
    }

    // ---- Slice 8 follow-up: source viewer In/Out marks -------------------
    // Select the 5-frame s-blue clip, step to frame 2 and mark In, step to
    // the end (frame 4, clamped) and mark Out, then Insert on V2 at frame 0.
    // The placed clip must carry source_in = 2 and duration = 3 (frames 2..4).
    int blueRow = -1;
    for (int row = 0; row < m_bin->count(); ++row) {
        if (m_bin->item(row)->data(Library::RoleSourceId).toString() == QLatin1String("s-blue")) {
            blueRow = row;
            break;
        }
    }
    bool sourceMarksOk = false;
    bool sourceInsertOk = false;
    bool sourceInsertUndone = false;
    int sourceInFrame = -1;
    int sourceOutFrame = -1;
    int sourcePreviewFrame = -1;
    if (blueRow >= 0) {
        m_bin->setCurrentRow(blueRow);
        clearSourceMarks();
        sourceStep(1);
        sourceStep(1);
        const bool markInOk = sourceMarkIn();
        sourceStep(1);
        sourceStep(1);
        sourceStep(1); // clamps at the last frame (4) of the 5-frame clip
        const bool markOutOk = sourceMarkOut();
        sourceInFrame = sourceIn();
        sourceOutFrame = sourceOut();
        sourcePreviewFrame = m_sourcePreview->frame();
        const bool previewOk = m_sourcePreview->hasImage() && sourcePreviewFrame == 4;
        sourceMarksOk = markInOk && markOutOk && sourceInFrame == 2 && sourceOutFrame == 4
            && previewOk && m_sourceRangeLabel->text().contains(QStringLiteral("(3 fr)"));

        m_timeline->setActiveTrack(QStringLiteral("v2"));
        m_playhead = 0;
        m_timeline->setPlayhead(0);
        updateStatusBar();
        insertFromBin();
        QJsonObject ranged;
        const QJsonArray insertedClips = findTrackObject(m_status, QStringLiteral("v2"))
                                             .value(QStringLiteral("clips")).toArray();
        for (const QJsonValue &value : insertedClips) {
            const QJsonObject clip = value.toObject();
            if (clip.value(QStringLiteral("source_id")).toString() == QLatin1String("s-blue")) {
                ranged = clip;
            }
        }
        sourceInsertOk = ranged.value(QStringLiteral("source_in")).toInt(-1) == 2
            && ranged.value(QStringLiteral("duration")).toInt(-1) == 3
            && ranged.value(QStringLiteral("start")).toInt(-1) == 0;
        undo();
        bool stillThere = false;
        const QJsonArray clipsAfterUndo = findTrackObject(m_status, QStringLiteral("v2"))
                                              .value(QStringLiteral("clips")).toArray();
        for (const QJsonValue &value : clipsAfterUndo) {
            if (value.toObject().value(QStringLiteral("source_id")).toString() == QLatin1String("s-blue")) {
                stillThere = true;
            }
        }
        sourceInsertUndone = !stillThere;
        clearSourceMarks();
    }

    // Async preview still: loadPreview must return to the UI immediately even
    // though the host renders on melt, and the result must arrive through the
    // event loop from the worker thread.
    bool asyncStillOk = false;
    qint64 asyncStillReturnMs = -1;
    qint64 asyncStillWaitMs = -1;
    bool asyncSourceOk = false;
    qint64 asyncSourceReturnMs = -1;
    qint64 asyncSourceWaitMs = -1;
    {
        const int durationForAsync = qMax(1, m_status.value(QStringLiteral("duration_frames")).toInt());
        const int asyncFrame = qBound(0, 5, durationForAsync - 1);
        const bool wasSmoke = m_smokeMode;
        // Pause the debounce/autosave timers so nothing else calls loadPreview
        // while the event loop is pumped for the async result.
        const bool autosaveWasActive = m_autosaveTimer.isActive();
        m_previewTimer.stop();
        m_autosaveTimer.stop();
        m_smokeMode = false;
        invalidatePreviewCache();
        m_previewCacheRevision = m_status.value(QStringLiteral("revision")).toInt(-1);
        QElapsedTimer returnTimer;
        returnTimer.start();
        loadPreview(asyncFrame);
        asyncStillReturnMs = returnTimer.elapsed();
        QElapsedTimer waitTimer;
        waitTimer.start();
        while (waitTimer.elapsed() < 60000
               && (m_stillRequestToken != 0 || !m_preview->hasImage()
                   || m_preview->frame() != asyncFrame)) {
            QApplication::processEvents(QEventLoop::AllEvents, 20);
        }
        asyncStillWaitMs = waitTimer.elapsed();
        asyncStillOk = asyncStillReturnMs < 100 && m_preview->hasImage()
            && m_preview->frame() == asyncFrame && m_stillRequestToken == 0;

        // Async source viewer: a frame request returns to the UI immediately
        // and the still lands from the worker thread. s-blue was already
        // fetched synchronously earlier, so re-request just frame 0.
        if (blueRow >= 0 && m_bin->currentItem()
            && m_bin->currentItem()->data(Library::RoleSourceId).toString()
                   == QLatin1String("s-blue")) {
            const SourceRange savedRange = m_sourceRanges.value(QStringLiteral("s-blue"));
            const int savedFrame = savedRange.frame;
            m_sourceRanges[QStringLiteral("s-blue")].frame = 0;
            m_sourceFrameCache.remove(QStringLiteral("s-blue|0"));
            QElapsedTimer sourceTimer;
            sourceTimer.start();
            refreshSourceViewer();
            asyncSourceReturnMs = sourceTimer.elapsed();
            QElapsedTimer sourceWait;
            sourceWait.start();
            while (sourceWait.elapsed() < 30000
                   && (!m_sourceFrameCache.contains(QStringLiteral("s-blue|0"))
                       || m_sourcePreview->frame() != 0)) {
                QApplication::processEvents(QEventLoop::AllEvents, 20);
            }
            asyncSourceWaitMs = sourceWait.elapsed();
            asyncSourceOk = asyncSourceReturnMs < 100 && m_sourcePreview->hasImage()
                && m_sourcePreview->frame() == 0
                && m_sourceFrameCache.contains(QStringLiteral("s-blue|0"));
            m_sourceRanges[QStringLiteral("s-blue")].frame = savedFrame;
        }

        m_smokeMode = wasSmoke;
        if (autosaveWasActive) {
            m_autosaveTimer.start();
        }
        // Restore the still at the smoke playhead for whatever follows.
        loadPreview(m_playhead);
        refreshSourceViewer();
    }

    // QoL Batch B: viewer zoom and overlays, preview audio, buffering chip,
    // mid-playback error banner with Retry, Loop Zone, Source playback and the
    // held-Alt viewer peek. All playback here is dry-run (no ffplay window).
    bool viewerZoomOk = false;
    bool viewerOverlayOk = false;
    bool previewAudioOk = false;
    bool bufferingSurfaceOk = false;
    bool playbackErrorOk = false;
    bool loopZoneOk = false;
    bool sourcePlaybackOk = false;
    bool peekOk = false;
    const int savedPlayheadForQol = m_playhead;
    const int savedVolumeForQol = previewVolume();
    const bool savedMutedForQol = previewMuted();

    setViewerMode(false);
    setViewerZoom(1);
    const bool zoomActual = viewerZoom() == 1
        && m_preview->zoomMode() == PreviewWidget::ZoomActual
        && m_viewerZoomLabel && m_viewerZoomLabel->text() == QStringLiteral("100%")
        && m_actZoom100 && m_actZoom100->isChecked()
        && m_actZoomFit && !m_actZoomFit->isChecked();
    m_preview->resetPan();
    m_preview->panBy(QPointF(24.0, 14.0));
    const bool panMoved = !m_preview->pan().isNull();
    setViewerZoom(2);
    const bool zoomDouble = viewerZoom() == 2
        && m_preview->zoomMode() == PreviewWidget::ZoomDouble
        && m_viewerZoomLabel && m_viewerZoomLabel->text() == QStringLiteral("200%")
        && m_actZoom200 && m_actZoom200->isChecked();
    m_preview->resetPan();
    const QPoint panStart(m_preview->width() / 2, m_preview->height() / 2);
    dragMouse(m_preview, panStart, panStart + QPoint(30, 18));
    const bool dragPan = !m_preview->pan().isNull();
    setViewerZoom(0);
    const bool zoomFit = viewerZoom() == 0
        && m_preview->zoomMode() == PreviewWidget::ZoomFit
        && m_preview->pan().isNull()
        && m_viewerZoomLabel && m_viewerZoomLabel->text().startsWith(QStringLiteral("Fit "))
        && m_actZoomFit && m_actZoomFit->isChecked();
    viewerZoomOk = zoomActual && panMoved && zoomDouble && dragPan && zoomFit;

    const bool overlaysBefore = !m_preview->safeAreaVisible() && !m_preview->centerCrossVisible();
    m_actSafeArea->setChecked(true);
    m_actCenterCross->setChecked(true);
    const bool overlaysOn = m_preview->safeAreaVisible() && m_preview->centerCrossVisible()
        && m_sourcePreview->safeAreaVisible() && m_sourcePreview->centerCrossVisible();
    m_actSafeArea->setChecked(false);
    m_actCenterCross->setChecked(false);
    const bool overlaysOff = !m_preview->safeAreaVisible() && !m_preview->centerCrossVisible()
        && !m_sourcePreview->safeAreaVisible() && !m_sourcePreview->centerCrossVisible();
    viewerOverlayOk = overlaysBefore && overlaysOn && overlaysOff;

    // Preview volume and mute are persisted and reach ffplay's command line.
    stopPlayback();
    setPlaybackDryRun(true);
    setPlaybackChunkFrames(3);
    setPreviewMuted(false);
    setPreviewVolume(37);
    m_playhead = 0;
    m_timeline->setPlayhead(0);
    updateStatusBar();
    togglePlayback();
    const QStringList volumeArgs = m_player.lastArgs();
    const int volumeIndex = volumeArgs.indexOf(QStringLiteral("-volume"));
    const bool volumeArgOk = isPlaying() && volumeIndex >= 0
        && volumeIndex + 1 < volumeArgs.size()
        && volumeArgs.at(volumeIndex + 1) == QStringLiteral("37");
    const bool volumeStored = previewVolume() == 37
        && m_player.volume() == 37 && !m_player.isMuted()
        && QSettings().value(QStringLiteral("playback/volume")).toInt() == 37;
    stopPlayback();
    setPreviewMuted(true);
    togglePlayback();
    const QStringList mutedArgs = m_player.lastArgs();
    const int mutedIndex = mutedArgs.indexOf(QStringLiteral("-volume"));
    const bool mutedArgOk = isPlaying() && mutedIndex >= 0
        && mutedIndex + 1 < mutedArgs.size()
        && mutedArgs.at(mutedIndex + 1) == QStringLiteral("0");
    const bool muteStored = previewMuted() && m_player.isMuted()
        && m_sourcePlayer.isMuted()
        && QSettings().value(QStringLiteral("playback/muted")).toBool();
    stopPlayback();
    setPreviewMuted(false);
    setPreviewVolume(37);
    previewAudioOk = volumeArgOk && volumeStored && mutedArgOk && muteStored;

    // Buffering chip: elapsed time grows while buffering, and the chip clears
    // once the first chunk is playing. A failed chunk shows the inline banner;
    // clicking its Retry button restarts playback.
    stopPlayback();
    m_playhead = 0;
    m_timeline->setPlayhead(0);
    updateStatusBar();
    togglePlayback();
    const bool bufferingCleared = isPlaying() && !m_preview->isBuffering();
    m_preview->setBuffering(true);
    QElapsedTimer bufferWait;
    bufferWait.start();
    while (bufferWait.elapsed() < 600 && m_preview->bufferingElapsedMs() < 20) {
        QApplication::processEvents(QEventLoop::AllEvents, 5);
    }
    const bool bufferingShown = m_preview->isBuffering()
        && m_preview->bufferingElapsedMs() >= 20;
    bufferingSurfaceOk = bufferingCleared && bufferingShown;
    showPlaybackErrorBanner(QStringLiteral("simulated chunk failure"));
    const bool bannerShown = m_preview->hasErrorBanner()
        && m_preview->errorBanner().contains(QStringLiteral("simulated chunk failure"))
        && !isPlaying() && !m_preview->isBuffering();
    const QRect retryRect = m_preview->retryButtonRect();
    const bool retryValid = retryRect.isValid() && m_preview->isVisible();
    if (retryValid) {
        clickMouse(m_preview, retryRect.center());
    }
    const bool retryStarted = isPlaying() && !m_preview->hasErrorBanner()
        && !m_preview->isBuffering();
    playbackErrorOk = bufferingCleared && bufferingShown && bannerShown && retryValid && retryStarted;

    // Loop Zone: playback wraps at the zone end back to the zone start.
    stopPlayback();
    const QJsonValue savedZoneForQol = m_status.value(QStringLiteral("zone"));
    m_status.insert(QStringLiteral("zone"),
                    QJsonObject{{QStringLiteral("start"), 0}, {QStringLiteral("duration"), 2}});
    m_playhead = 0;
    m_timeline->setPlayhead(0);
    updateStatusBar();
    setLoopZoneEnabled(true);
    setPlaybackChunkFrames(1);
    togglePlayback();
    const bool loopStarted = isPlaying();
    bool sawOne = false;
    bool wrappedToZero = false;
    QElapsedTimer loopWait;
    loopWait.start();
    // Dry-run chunks still call preview.playback, so allow generous time for
    // three chunk renders on a slow or loaded build machine.
    while (loopWait.elapsed() < 8000 && !(sawOne && wrappedToZero)) {
        QApplication::processEvents(QEventLoop::AllEvents, 10);
        if (m_playhead == 1) {
            sawOne = true;
        } else if (sawOne && m_playhead == 0) {
            wrappedToZero = true;
        }
    }
    const bool loopStillPlaying = isPlaying();
    stopPlayback();
    setLoopZoneEnabled(false);
    setPlaybackChunkFrames(50);
    if (savedZoneForQol.isUndefined()) {
        m_status.remove(QStringLiteral("zone"));
    } else {
        m_status.insert(QStringLiteral("zone"), savedZoneForQol);
    }
    loopZoneOk = loopStarted && sawOne && wrappedToZero && loopStillPlaying && !isPlaying();

    // Source playback: Space in the Source viewer plays the selected clip,
    // honouring In/Out with -ss/-t and the preview volume.
    if (blueRow >= 0) {
        m_bin->setCurrentRow(blueRow);
    }
    setViewerMode(true);
    const SourceRange savedBlueRange = m_sourceRanges.value(QStringLiteral("s-blue"));
    SourceRange &blueRange = m_sourceRanges[QStringLiteral("s-blue")];
    blueRange.frame = 1;
    blueRange.in = 1;
    blueRange.out = 3;
    startSourcePlayback();
    const bool sourcePlaying = isSourcePlaying() && m_sourcePlayer.isRunning()
        && m_viewerStack && m_viewerStack->currentIndex() == 0;
    const QStringList sourceArgs = m_sourcePlayer.lastArgs();
    const double sourceFps = qMax(1.0, projectFps());
    const int ssIndex = sourceArgs.indexOf(QStringLiteral("-ss"));
    const int tIndex = sourceArgs.indexOf(QStringLiteral("-t"));
    const int sourceVolumeIndex = sourceArgs.indexOf(QStringLiteral("-volume"));
    const bool sourceRangeArgs = ssIndex >= 0 && ssIndex + 1 < sourceArgs.size()
        && qAbs(sourceArgs.at(ssIndex + 1).toDouble() - 1.0 / sourceFps) < 0.002
        && tIndex >= 0 && tIndex + 1 < sourceArgs.size()
        && qAbs(sourceArgs.at(tIndex + 1).toDouble() - 3.0 / sourceFps) < 0.002
        && sourceVolumeIndex >= 0 && sourceVolumeIndex + 1 < sourceArgs.size()
        && sourceArgs.at(sourceVolumeIndex + 1) == QStringLiteral("37");
    stopSourcePlayback();
    m_sourceRanges[QStringLiteral("s-blue")] = savedBlueRange;
    setViewerMode(false);
    sourcePlaybackOk = sourcePlaying && sourceRangeArgs && !isSourcePlaying();

    // Held Alt peeks at the other viewer and restores on release.
    m_timeline->setFocus();
    const bool peekBefore = !m_sourceViewerShown;
    QKeyEvent altPressEvent(QEvent::KeyPress, Qt::Key_Alt, Qt::AltModifier);
    QCoreApplication::sendEvent(this, &altPressEvent);
    QElapsedTimer peekWait;
    peekWait.start();
    while (peekWait.elapsed() < 1500 && !m_sourceViewerShown) {
        QApplication::processEvents(QEventLoop::AllEvents, 10);
    }
    const bool peekSwitched = m_sourceViewerShown && m_peekActive
        && m_viewerStack && m_viewerStack->currentIndex() == 0;
    QKeyEvent altReleaseEvent(QEvent::KeyRelease, Qt::Key_Alt, Qt::NoModifier);
    QCoreApplication::sendEvent(this, &altReleaseEvent);
    QApplication::processEvents();
    const bool peekRestored = !m_sourceViewerShown && !m_peekActive && m_viewerStack
        && m_viewerStack->currentIndex() == 1;
    peekOk = peekBefore && peekSwitched && peekRestored;

    // Restore the smoke state used by the playback checks below.
    stopPlayback();
    setPlaybackDryRun(false);
    setPlaybackChunkFrames(50);
    setPreviewVolume(savedVolumeForQol);
    setPreviewMuted(savedMutedForQol);
    setViewerMode(false);
    m_playhead = savedPlayheadForQol;
    m_timeline->setPlayhead(savedPlayheadForQol);
    updateStatusBar();
    loadPreview(savedPlayheadForQol);

    // Real-time playback: the player is driven dry (no ffplay window), but the
    // host still renders the preview clip from the proxies-first path.
    stopPlayback();
    setPlaybackDryRun(true);
    setPlaybackChunkFrames(3);
    m_playhead = 0;
    m_timeline->setPlayhead(0);
    updateStatusBar();
    togglePlayback();
    const bool playbackStarted = isPlaying();
    const QString playbackProgram = m_player.lastProgram();
    const QStringList playbackArgs = m_player.lastArgs();
    const bool playbackCommand = playbackProgram.contains(QStringLiteral("ffplay"), Qt::CaseInsensitive)
        && playbackArgs.contains(QStringLiteral("-autoexit"))
        && !playbackArgs.contains(QStringLiteral("-nodisp"))
        && playbackArgs.contains(QStringLiteral("-i"));
    const QString playbackClip = QDir(m_session.sessionDir()).filePath(QStringLiteral("preview/playback.mp4"));
    const bool playbackClipExists = QFileInfo::exists(playbackClip)
        && QFileInfo(playbackClip).size() > 0;
    // Audio meter: fed from the rendered preview clip's stereo peak/RMS
    // buckets (the fixture has audible audio at the start of the project).
    const int meterBuckets = meterBucketCount();
    const float meterPeakMaxValue = meterPeakMax();
    const float meterLivePeak = meterCurrentPeak();
    const bool meterSignal = meterBuckets > 0 && meterPeakMaxValue > 0.01f;
    togglePlayback();
    const bool playbackStopped = !isPlaying();
    const bool meterReset = meterBucketCount() == 0 && meterCurrentPeak() < 0.0001f;
    setPlaybackDryRun(false);
    setPlaybackChunkFrames(50);

    // Main M6: reopen the archived autosave as a new session copy. The
    // snapshot restore above switched to a copy, so return to the original
    // smoke session first, then reopen its recovered archive from backups/.
    QString backupOpenError;
    const bool backupOriginalReopened = openSession(snapSessionDir, &backupOpenError);
    // Opening the session refreshes its preview, which materialises
    // working.kdenlive and clears the old autosave; write a fresh crash-safety
    // snapshot so the original session still ends with one, as before M6.
    if (backupOriginalReopened) {
        autosaveNow();
    }
    const bool backupRestoreOk = backupOriginalReopened && !recoveredArchive.isEmpty()
        && restoreBackup(recoveredArchive, &backupOpenError);
    const QString backupSessionDir = m_session.sessionDir();
    const bool recoveryArchiveReopened = backupRestoreOk
        && backupSessionDir != snapSessionDir
        && archivedRevision > 0
        && m_status.value(QStringLiteral("revision")).toInt() == archivedRevision
        && m_status.value(QStringLiteral("journal_entries")).toInt() == 0
        && !sourceById(QStringLiteral("s-blue")).isEmpty()
        && findTrackObject(m_status, QStringLiteral("v1"))
               .value(QStringLiteral("clips")).toArray().size() == 1
        && m_bin->count() >= 1
        && QFileInfo::exists(QDir(backupSessionDir).filePath(QStringLiteral("session.json")));

    // Main M7: collect the session and its media into one portable archive,
    // then restore it as a self-contained, editable session copy.
    QString archiveError;
    const QString archivePath =
        QDir(backupSessionDir).filePath(QStringLiteral("smoke-project.widearchive"));
    const QJsonObject archiveResult =
        backupRestoreOk ? exportProjectArchive(archivePath, &archiveError) : QJsonObject();
    const bool archiveCreated = !archiveResult.isEmpty()
        && archiveResult.value(QStringLiteral("format")).toString()
               == QLatin1String("widevideo-archive/1")
        && archiveResult.value(QStringLiteral("revision")).toInt() == archivedRevision
        && archiveResult.value(QStringLiteral("media")).toInt() >= 1
        && archiveResult.value(QStringLiteral("missing_media")).toArray().isEmpty()
        && QFileInfo::exists(archivePath) && QFileInfo(archivePath).size() > 0;
    const bool archiveRestored =
        archiveCreated && restoreProjectArchive(archivePath, &archiveError);
    const QString archiveSessionDir = m_session.sessionDir();
    const QString archiveBlueResource =
        sourceById(QStringLiteral("s-blue")).value(QStringLiteral("resource")).toString();
    const bool archivePortableMedia = archiveRestored && archiveSessionDir != backupSessionDir
        && archiveBlueResource.startsWith(QStringLiteral("media/"))
        && QFileInfo::exists(QDir(archiveSessionDir).filePath(archiveBlueResource));
    const int archiveRevisionBefore = m_status.value(QStringLiteral("revision")).toInt();
    bool archiveEditable = false;
    if (archivePortableMedia) {
        QJsonObject marker;
        marker.insert(QStringLiteral("id"), QStringLiteral("archive-check"));
        marker.insert(QStringLiteral("frame"), 7);
        marker.insert(QStringLiteral("text"), QStringLiteral("Archive check"));
        const QJsonArray operations{QJsonObject{
            {QStringLiteral("op"), QStringLiteral("add_marker")},
            {QStringLiteral("marker"), marker},
        }};
        QString archiveEditError;
        bool markerPresent = false;
        if (commitOperations(QStringLiteral("archive check"), operations, &archiveEditError)) {
            for (const QJsonValue &value : m_status.value(QStringLiteral("markers")).toArray()) {
                if (value.toObject().value(QStringLiteral("id")).toString()
                    == QLatin1String("archive-check")) {
                    markerPresent = true;
                }
            }
        }
        archiveEditable = markerPresent
            && m_status.value(QStringLiteral("revision")).toInt() == archiveRevisionBefore + 1;
    }

    // Layout pass: icon-only library actions, pill toolbars, viewer headers
    // and zero-height dock titles (plus the theme toggle living in settings).
    // Duplicate audit: title pills keep only Open and Save plus the palette,
    // settings and snapshot tools; editing, marker, snap and zoom tools exist
    // once in the timeline row; the theme action is not in any menu.
    // Pending layout requests are flushed first so the toolbar sizes are
    // settled before the overflow checks below.
    QCoreApplication::sendPostedEvents(nullptr, QEvent::LayoutRequest);
    const QDockWidget *timelineDockWidget = findChild<QDockWidget *>(QStringLiteral("timelineDock"));
    const QToolBar *timelineBar = findChild<QToolBar *>(QStringLiteral("timelineToolbar"));
    const QToolBar *timelineRightBar = findChild<QToolBar *>(QStringLiteral("timelineToolbarRight"));
    const QToolBar *viewBar = findChild<QToolBar *>(QStringLiteral("viewToolbar"));
    const auto toolbarOverflow = [](const QToolBar *bar) {
        if (!bar) {
            return false;
        }
        const QToolButton *ext = bar->findChild<QToolButton *>(QStringLiteral("qt_toolbar_ext_button"));
        // Qt can leave the extension button shown for a frame while a pending
        // layout settles even when the bar is wide enough for every action, so
        // count overflow only when the bar is narrower than its full contents.
        return ext && ext->isVisible() && bar->sizeHint().width() > bar->width();
    };
    bool themeInMenu = false;
    for (QAction *menuAction : m_menuBar->actions()) {
        if (QMenu *menu = menuAction->menu()) {
            if (menu->actions().contains(m_actTheme)) {
                themeInMenu = true;
            }
        }
    }
    const bool dedupeOk = m_toolBar && m_toolBar->actions().size() == 2
        && viewBar && viewBar->actions().size() == 3
        && !viewBar->actions().contains(m_actSnap)
        && !viewBar->actions().contains(m_actUndo)
        && timelineBar && timelineBar->actions().size() == 10
        && timelineBar->actions().contains(m_actUndo)
        && timelineBar->actions().contains(m_actRedo)
        && timelineBar->actions().contains(m_actSplit)
        && timelineBar->actions().contains(m_actLift)
        && timelineBar->actions().contains(m_actExtract)
        && timelineBar->actions().contains(m_actDuplicate)
        && timelineBar->actions().contains(m_actAddMarker)
        && timelineBar->actions().contains(m_actRemoveMarker)
        && !timelineBar->actions().contains(m_actSnap)
        && timelineRightBar && timelineRightBar->actions().size() == 6
        && timelineRightBar->actions().contains(m_actSnap)
        && timelineRightBar->actions().contains(m_actFollowPlayhead)
        && !m_actRemoveMarker->icon().isNull()
        && !themeInMenu
        && !toolbarOverflow(timelineBar) && !toolbarOverflow(timelineRightBar);
    const bool redesignOk = settingsThemeOk && settingsCategoriesOk
        && findChild<QLabel *>(QStringLiteral("viewerMeta")) != nullptr
        && findChild<QLabel *>(QStringLiteral("viewerDoc")) != nullptr
        && m_btnFavorite && m_btnFavorite->text().isEmpty()
        && m_btnFavorite->property("iconOnly").toBool()
        && m_btnKeywords && m_btnKeywords->text().isEmpty()
        && m_btnKeywords->property("iconOnly").toBool()
        && m_toolBar && m_toolBar->property("pill").toBool()
        && viewBar != nullptr
        && findChild<QToolBar *>(QStringLiteral("cornerToolbar")) != nullptr
        && findChild<QToolButton *>(QStringLiteral("renderCornerButton")) != nullptr
        && timelineBar != nullptr
        && timelineRightBar != nullptr
        && dedupeOk
        && findChild<QToolButton *>(QStringLiteral("viewerViewMenu")) != nullptr
        && findChild<QToolButton *>(QStringLiteral("viewerViewMenu"))->menu() != nullptr
        && timelineDockWidget && timelineDockWidget->titleBarWidget() != nullptr
        && timelineDockWidget->titleBarWidget()->height() == 0
        && findChild<QCheckBox *>(QStringLiteral("launcherSkip")) == nullptr;

    // File menu: import and export entries live in their own submenus, and
    // the command palette still resolves Import Media through the nested menu.
    QMenu *fileMenuNode = nullptr;
    for (QAction *menuAction : m_menuBar->actions()) {
        if (menuAction->menu() && menuAction->text() == QStringLiteral("&File")) {
            fileMenuNode = menuAction->menu();
        }
    }
    auto submenuOf = [](QMenu *menu, const QString &title) -> QMenu * {
        if (!menu) {
            return nullptr;
        }
        for (QAction *action : menu->actions()) {
            if (action->menu() && action->text() == title) {
                return action->menu();
            }
        }
        return nullptr;
    };
    auto menuHasPrefix = [](QMenu *menu, const QString &prefix) {
        if (!menu) {
            return false;
        }
        for (QAction *action : menu->actions()) {
            if (action->text().startsWith(prefix)) {
                return true;
            }
        }
        return false;
    };
    QMenu *importMenuNode = submenuOf(fileMenuNode, QStringLiteral("&Import"));
    QMenu *exportMenuNode = submenuOf(fileMenuNode, QStringLiteral("&Export"));
    bool importCommandWired = false;
    for (const CommandEntry &entry : m_commands) {
        if (entry.id == QStringLiteral("file.import_media") && entry.action) {
            importCommandWired = true;
        }
    }
    const bool fileSubmenusOk = importMenuNode && exportMenuNode
        && menuHasPrefix(importMenuNode, QStringLiteral("Import &Media"))
        && menuHasPrefix(importMenuNode, QStringLiteral("Import &FCPXML"))
        && menuHasPrefix(importMenuNode, QStringLiteral("Import &EDL"))
        && menuHasPrefix(importMenuNode, QStringLiteral("&Restore Project Archive"))
        && menuHasPrefix(exportMenuNode, QStringLiteral("&Render"))
        && menuHasPrefix(exportMenuNode, QStringLiteral("Export &EDL"))
        && menuHasPrefix(exportMenuNode, QStringLiteral("Export FCP&XML"))
        && menuHasPrefix(exportMenuNode, QStringLiteral("Export Project &Archive"))
        && !menuHasPrefix(fileMenuNode, QStringLiteral("&Import Media"))
        && !menuHasPrefix(fileMenuNode, QStringLiteral("&Render"))
        && importCommandWired;

    // Unsaved-changes tracking: clean after open, dirty after edits, and
    // clean again once saved to a project file (then remove the smoke copy).
    const bool dirtyAfterEdits = isDirty();
    const QString smokeSavePath =
        QDir(m_session.sessionDir()).filePath(QStringLiteral("smoke-saved.kdenlive"));
    QFile::remove(smokeSavePath);
    const bool smokeSaveOk = saveProjectTo(smokeSavePath);
    const bool dirtyClearedAfterSave = smokeSaveOk && !isDirty()
        && m_savedRevision == m_status.value(QStringLiteral("revision")).toInt(-1);
    QFile::remove(smokeSavePath);
    const bool dirtyStateOk = dirtyCleanAtOpen && dirtyAfterEdits && dirtyClearedAfterSave;

    // QoL Batch C: Library sort and unused filter, usage markers, details
    // strip and tooltip, multi-select favorite/keywords, safe removal with an
    // undo path, Explorer file drops on the grid and drops on the timeline.
    bool librarySortOk = false;
    bool libraryDateSortOk = false;
    bool libraryUnusedFilterOk = false;
    bool libraryUsageOk = false;
    bool libraryDetailsOk = false;
    bool libraryMultiFavoriteOk = false;
    bool libraryMultiKeywordsOk = false;
    bool libraryRemoveUsedOk = false;
    bool libraryRevealOk = false;
    bool libraryTimelineDropOk = false;
    bool libraryViewportDropOk = false;
    {
        // The archive-restored session came from the early autosave, where
        // s-blue is not on the timeline yet. Switch back to the original smoke
        // session so usage, reveal and removal checks see its s-blue clips.
        QString librarySessionError;
        openSession(snapSessionDir, &librarySessionError);
        Q_UNUSED(librarySessionError);
        const int savedSort = librarySortMode();
        const bool savedUnused = libraryUnusedOnly();
        const int savedPlayhead = m_playhead;
        m_timeline->resetZoom();
        setLibrarySearch(QString());
        setLibraryFavoritesOnly(false);
        setLibraryUnusedOnly(false);
        setLibrarySortMode(0);
        m_bin->clearSelection();
        m_timeline->setActiveTrack(QStringLiteral("v1"));

        const int sourcesBeforeImport = m_status.value(QStringLiteral("sources")).toArray().size();
        const QString libraryImportId = importMediaFile(importPath);
        const QJsonObject libraryImportSource = sourceById(libraryImportId);
        const bool importAddedOk = !libraryImportId.isEmpty()
            && m_status.value(QStringLiteral("sources")).toArray().size() == sourcesBeforeImport + 1
            && Library::addedFromExtra(libraryImportSource.value(QStringLiteral("extra")).toObject())
                   .isValid()
            && sourceUsageCount(libraryImportId) == 0;

        // Sort modes: Name, Duration, Date Added and Proxy State each produce
        // their documented order, and the chosen mode persists in QSettings.
        setLibrarySortMode(1);
        QSettings().sync();
        bool sortedByName = m_bin->count() > 1
            && QSettings().value(QStringLiteral("library/sort")).toInt() == 1;
        for (int row = 1; row < m_bin->count() && sortedByName; ++row) {
            if (QString::compare(m_bin->item(row - 1)->text(), m_bin->item(row)->text(),
                                 Qt::CaseInsensitive) > 0) {
                sortedByName = false;
            }
        }
        setLibrarySortMode(2);
        bool sortedByDuration = m_bin->count() > 1
            && QSettings().value(QStringLiteral("library/sort")).toInt() == 2;
        for (int row = 1; row < m_bin->count() && sortedByDuration; ++row) {
            if (m_bin->item(row - 1)->data(Library::RoleLength).toInt()
                > m_bin->item(row)->data(Library::RoleLength).toInt()) {
                sortedByDuration = false;
            }
        }
        setLibrarySortMode(3);
        QSettings().sync();
        bool sortedByDate = m_bin->count() > 1
            && QSettings().value(QStringLiteral("library/sort")).toInt() == 3
            && m_bin->item(0)->data(Library::RoleSourceId).toString() == libraryImportId
            && m_bin->item(0)->data(Library::RoleAdded).toDateTime().isValid();
        for (int row = 1; row < m_bin->count() && sortedByDate; ++row) {
            const QDateTime prev = m_bin->item(row - 1)->data(Library::RoleAdded).toDateTime();
            const QDateTime cur = m_bin->item(row)->data(Library::RoleAdded).toDateTime();
            if (cur.isValid() && !prev.isValid()) {
                sortedByDate = false;
            } else if (prev.isValid() && cur.isValid() && cur > prev) {
                sortedByDate = false;
            }
        }
        setLibrarySortMode(5);
        const auto proxyRank = [](const QString &state) {
            if (state == QLatin1String("proxied")) {
                return 0;
            }
            if (state == QLatin1String("stale")) {
                return 1;
            }
            if (state == QLatin1String("candidate")) {
                return 2;
            }
            return 3;
        };
        bool sortedByProxy = m_bin->count() > 1
            && QSettings().value(QStringLiteral("library/sort")).toInt() == 5;
        for (int row = 1; row < m_bin->count() && sortedByProxy; ++row) {
            const int prev = proxyRank(m_bin->item(row - 1)->data(Library::RoleProxy).toString());
            const int cur = proxyRank(m_bin->item(row)->data(Library::RoleProxy).toString());
            if (prev > cur) {
                sortedByProxy = false;
            }
        }
        setLibrarySortMode(0);
        librarySortOk = importAddedOk && sortedByName && sortedByDuration && sortedByProxy;
        libraryDateSortOk = sortedByDate;

        // Usage marker and details strip for the used s-blue source.
        const int blueRowNow = rowForSource(QStringLiteral("s-blue"));
        bool usageOk = false;
        bool detailsOk = false;
        if (blueRowNow >= 0) {
            m_bin->setCurrentRow(blueRowNow);
            const int blueUsage = sourceUsageCount(QStringLiteral("s-blue"));
            const QString blueDetails = libraryDetailsText(QStringLiteral("s-blue"));
            refreshLibraryDetails();
            const QJsonObject blueProbe = libraryProbe(QStringLiteral("s-blue"));
            const QJsonObject video = blueProbe.value(QStringLiteral("video")).toObject();
            const int width = video.value(QStringLiteral("width")).toInt(0);
            const int height = video.value(QStringLiteral("height")).toInt(0);
            const QString codec = video.value(QStringLiteral("codec")).toString().toUpper();
            const QString probedPath = blueProbe.value(QStringLiteral("path")).toString();
            const QString resource = sourceById(QStringLiteral("s-blue"))
                                         .value(QStringLiteral("resource")).toString();
            const QString shownPath = QDir::toNativeSeparators(
                probedPath.isEmpty() ? resource : probedPath);
            const QListWidgetItem *blueItem = m_bin->item(blueRowNow);
            const int importedRow = rowForSource(libraryImportId);
            usageOk = blueUsage > 0 && blueItem
                && blueItem->data(Library::RoleUsageCount).toInt() == blueUsage
                && blueItem->toolTip().contains(QStringLiteral("Used on timeline:"))
                && importedRow >= 0
                && m_bin->item(importedRow)->data(Library::RoleUsageCount).toInt() == 0
                && m_bin->item(importedRow)->toolTip().contains(
                    QStringLiteral("Not used on the timeline"));
            detailsOk = !blueDetails.isEmpty() && blueDetails.contains(QStringLiteral("Video"))
                && blueDetails.contains(shownPath) && blueDetails.contains(QStringLiteral("frames"))
                && !video.isEmpty() && width > 0 && height > 0
                && blueDetails.contains(QStringLiteral("%1x%2").arg(width).arg(height))
                && (codec.isEmpty() || blueDetails.contains(codec))
                && blueDetails.contains(QStringLiteral("fps"))
                && m_libraryDetails && m_libraryDetails->text() == blueDetails
                && m_libraryDetails->toolTip() == blueDetails
                && blueItem && blueItem->toolTip().contains(blueDetails);
        }
        libraryUsageOk = usageOk;
        libraryDetailsOk = detailsOk;

        // Unused-only filter hides s-blue and keeps the fresh import visible.
        const int totalRows = m_bin->count();
        setLibraryUnusedOnly(true);
        int visibleUnused = 0;
        bool everyVisibleUnused = true;
        for (int row = 0; row < m_bin->count(); ++row) {
            const QListWidgetItem *item = m_bin->item(row);
            if (item->isHidden()) {
                continue;
            }
            ++visibleUnused;
            if (item->data(Library::RoleUsageCount).toInt() > 0) {
                everyVisibleUnused = false;
            }
        }
        const int blueRowFiltered = rowForSource(QStringLiteral("s-blue"));
        const int importedRowFiltered = rowForSource(libraryImportId);
        const bool unusedFilterOn = libraryUnusedOnly() && everyVisibleUnused
            && blueRowFiltered >= 0 && m_bin->item(blueRowFiltered)->isHidden()
            && importedRowFiltered >= 0 && !m_bin->item(importedRowFiltered)->isHidden()
            && visibleUnused >= 1 && visibleUnused < totalRows;
        setLibraryUnusedOnly(false);
        int visibleAll = 0;
        for (int row = 0; row < m_bin->count(); ++row) {
            if (!m_bin->item(row)->isHidden()) {
                ++visibleAll;
            }
        }
        libraryUnusedFilterOk = unusedFilterOn && visibleAll == totalRows
            && !libraryUnusedOnly();

        // Multi-select favorite and keywords apply to every selected tile.
        const QStringList multiIds{QStringLiteral("s-blue"), libraryImportId};
        // Earlier smoke steps left s-blue favorited and keyworded. The engine
        // rejects a metadata write that changes nothing, so reset both sources
        // to an empty baseline first and record that as the undo target.
        for (const QString &id : multiIds) {
            const QJsonObject meta = sourceMetadata(id);
            if (!meta.isEmpty()
                && (meta.value(QStringLiteral("favorite")).toBool()
                    || !meta.value(QStringLiteral("keywords")).toArray().isEmpty())) {
                applySourceMetadata(id, false, QStringList());
            }
        }
        QHash<QString, bool> originalFavorite;
        QHash<QString, QString> originalKeywords;
        for (const QString &id : multiIds) {
            const QJsonObject meta = sourceMetadata(id);
            originalFavorite.insert(id, meta.value(QStringLiteral("favorite")).toBool());
            originalKeywords.insert(id, meta.value(QStringLiteral("keywords_text")).toString());
        }
        const auto selectBoth = [&]() {
            m_bin->clearSelection();
            const int importedRow = rowForSource(multiIds.at(1));
            if (importedRow >= 0) {
                m_bin->setCurrentRow(importedRow);
            }
            for (const QString &id : multiIds) {
                const int row = rowForSource(id);
                if (row >= 0) {
                    m_bin->item(row)->setSelected(true);
                }
            }
        };
        selectBoth();
        const bool bothSelected = selectedSourceIds().size() == 2;
        const int favoriteRevBefore = m_status.value(QStringLiteral("revision")).toInt();
        toggleFavoriteSelected();
        bool favoriteBoth = bothSelected
            && m_status.value(QStringLiteral("revision")).toInt() == favoriteRevBefore + 1
            && sourceMetadata(QStringLiteral("s-blue")).value(QStringLiteral("favorite")).toBool()
            && sourceMetadata(libraryImportId).value(QStringLiteral("favorite")).toBool();
        // Favorite sort puts the two just-favorited sources ahead of the rest.
        setLibrarySortMode(4);
        bool sortedByFavorite = m_bin->count() > 1
            && QSettings().value(QStringLiteral("library/sort")).toInt() == 4;
        for (int row = 1; row < m_bin->count() && sortedByFavorite; ++row) {
            const bool prevFav = m_bin->item(row - 1)->data(Library::RoleFavorite).toBool();
            const bool curFav = m_bin->item(row)->data(Library::RoleFavorite).toBool();
            if (!prevFav && curFav) {
                sortedByFavorite = false;
            }
        }
        undo();
        bool favoriteUndone = true;
        for (const QString &id : multiIds) {
            if (sourceMetadata(id).value(QStringLiteral("favorite")).toBool() != originalFavorite.value(id)) {
                favoriteUndone = false;
            }
        }
        libraryMultiFavoriteOk = favoriteBoth && sortedByFavorite && favoriteUndone;
        selectBoth();
        QString keywordError;
        const bool keywordsSet = setSourcesKeywords(
            multiIds, {QStringLiteral("alpha"), QStringLiteral("beta")}, &keywordError);
        const int importedRowAfterKeywords = rowForSource(libraryImportId);
        const bool keywordsBoth = bothSelected && keywordsSet
            && sourceMetadata(QStringLiteral("s-blue")).value(QStringLiteral("keywords_text")).toString()
                   == QStringLiteral("alpha, beta")
            && sourceMetadata(libraryImportId).value(QStringLiteral("keywords_text")).toString()
                   == QStringLiteral("alpha, beta")
            && importedRowAfterKeywords >= 0
            && m_bin->item(importedRowAfterKeywords)->data(Library::RoleKeywords).toString()
                   == QStringLiteral("alpha, beta");
        undo();
        selectBoth();
        bool keywordsUndone = true;
        for (const QString &id : multiIds) {
            if (sourceMetadata(id).value(QStringLiteral("keywords_text")).toString()
                != originalKeywords.value(id)) {
                keywordsUndone = false;
            }
        }
        libraryMultiKeywordsOk = keywordsBoth && keywordsUndone;

        // Reveal on Timeline jumps the playhead to the clip using s-blue.
        const int revealRow = rowForSource(QStringLiteral("s-blue"));
        if (revealRow >= 0) {
            m_bin->clearSelection();
            m_bin->setCurrentRow(revealRow);
            m_bin->item(revealRow)->setSelected(true);
            setViewerMode(true);
            revealSelectedOnTimeline();
            const QJsonObject selectedAfterReveal = findClip(m_selectedTrack, m_selectedClip);
            libraryRevealOk = !m_sourceViewerShown && !selectedAfterReveal.isEmpty()
                && selectedAfterReveal.value(QStringLiteral("source_id")).toString()
                       == QLatin1String("s-blue")
                && m_playhead == selectedAfterReveal.value(QStringLiteral("start")).toInt();
        }

        // Timeline drop: preview line tracks the pointer and the drop reuses the
        // existing Library source instead of importing it again.
        const QStringList displayRows = m_timeline->rowTrackIds();
        int dropRowIndex = displayRows.indexOf(QStringLiteral("v1"));
        if (dropRowIndex < 0 && !displayRows.isEmpty()) {
            dropRowIndex = 0;
        }
        const QString dropTrackId = dropRowIndex >= 0 ? displayRows.at(dropRowIndex) : QString();
        const int dropFrame = qMax(0, qRound(m_timeline->totalFrames()) - 1);
        const QPoint dropPoint = dropRowIndex >= 0
            ? m_timeline->pointForFrame(dropRowIndex, dropFrame)
            : QPoint();
        bool previewTracked = false;
        bool previewCleared = false;
        bool clipPlaced = false;
        bool clipUndone = false;
        if (dropRowIndex >= 0 && !dropTrackId.isEmpty()) {
            QMimeData dropMime;
            dropMime.setUrls({QUrl::fromLocalFile(importPath)});
            const int sourcesBeforeDrop = m_status.value(QStringLiteral("sources")).toArray().size();
            QDragEnterEvent enterEvent(dropPoint, Qt::CopyAction | Qt::MoveAction, &dropMime,
                                       Qt::LeftButton, Qt::NoModifier);
            QCoreApplication::sendEvent(m_timeline, &enterEvent);
            previewTracked = m_timeline->dropPreviewFrame() == dropFrame
                && m_timeline->dropPreviewTrack() == dropTrackId;
            QDragLeaveEvent leaveEvent;
            QCoreApplication::sendEvent(m_timeline, &leaveEvent);
            previewCleared = m_timeline->dropPreviewFrame() == -1
                && m_timeline->dropPreviewTrack().isEmpty();
            QDragEnterEvent enterAgain(dropPoint, Qt::CopyAction | Qt::MoveAction, &dropMime,
                                       Qt::LeftButton, Qt::NoModifier);
            QCoreApplication::sendEvent(m_timeline, &enterAgain);
            QDropEvent dropEvent(QPointF(dropPoint), Qt::CopyAction, &dropMime,
                                 Qt::LeftButton, Qt::NoModifier);
            QCoreApplication::sendEvent(m_timeline, &dropEvent);
            const QJsonArray droppedClips = findTrackObject(m_status, dropTrackId)
                                                .value(QStringLiteral("clips")).toArray();
            for (const QJsonValue &value : droppedClips) {
                const QJsonObject clip = value.toObject();
                if (clip.value(QStringLiteral("source_id")).toString() == libraryImportId
                    && clip.value(QStringLiteral("start")).toInt(-1) == dropFrame) {
                    clipPlaced = true;
                }
            }
            clipPlaced = clipPlaced
                && m_status.value(QStringLiteral("sources")).toArray().size() == sourcesBeforeDrop
                && m_timeline->dropPreviewFrame() == -1;
            undo();
            bool dropClipGone = true;
            const QJsonArray clipsAfterDropUndo = findTrackObject(m_status, dropTrackId)
                                                      .value(QStringLiteral("clips")).toArray();
            for (const QJsonValue &value : clipsAfterDropUndo) {
                if (value.toObject().value(QStringLiteral("source_id")).toString() == libraryImportId) {
                    dropClipGone = false;
                }
            }
            clipUndone = dropClipGone
                && m_status.value(QStringLiteral("sources")).toArray().size() == sourcesBeforeDrop;
        }
        libraryTimelineDropOk = previewTracked && previewCleared && clipPlaced && clipUndone;

        // Library grid drop: a new file dropped on the viewport is imported,
        // gets an added timestamp, and removing it keeps the media on disk.
        const QString copyPath = QDir(m_session.sessionDir()).filePath(
            QStringLiteral("import-drop.wav"));
        QFile::remove(copyPath);
        const bool copyMade = QFile::copy(importPath, copyPath);
        bool viewportImported = false;
        bool viewportRemoved = false;
        bool removeWarnOk = false;
        bool removeUsedOk = false;
        if (copyMade) {
            const int sourcesBeforeViewportDrop = m_status.value(QStringLiteral("sources")).toArray().size();
            QMimeData gridMime;
            gridMime.setUrls({QUrl::fromLocalFile(copyPath)});
            QDragEnterEvent gridEnter(QPoint(24, 24), Qt::CopyAction | Qt::MoveAction, &gridMime,
                                      Qt::LeftButton, Qt::NoModifier);
            QCoreApplication::sendEvent(m_bin->viewport(), &gridEnter);
            QDropEvent gridDrop(QPointF(24, 24), Qt::CopyAction, &gridMime,
                                Qt::LeftButton, Qt::NoModifier);
            QCoreApplication::sendEvent(m_bin->viewport(), &gridDrop);
            const QString normalizedCopy = QDir::fromNativeSeparators(copyPath);
            QString droppedSourceId;
            QElapsedTimer gridWait;
            gridWait.start();
            while (gridWait.elapsed() < 5000 && droppedSourceId.isEmpty()) {
                QCoreApplication::sendPostedEvents();
                QApplication::processEvents(QEventLoop::AllEvents, 20);
                for (const QJsonValue &value : m_status.value(QStringLiteral("sources")).toArray()) {
                    const QJsonObject source = value.toObject();
                    if (source.value(QStringLiteral("resource")).toString() == normalizedCopy) {
                        droppedSourceId = source.value(QStringLiteral("id")).toString();
                    }
                }
                if (m_status.value(QStringLiteral("sources")).toArray().size()
                    > sourcesBeforeViewportDrop && droppedSourceId.isEmpty()) {
                    // Import finished but the resource path did not match; stop waiting.
                    break;
                }
            }
            viewportImported = !droppedSourceId.isEmpty()
                && m_status.value(QStringLiteral("sources")).toArray().size()
                       == sourcesBeforeViewportDrop + 1
                && Library::addedFromExtra(sourceById(droppedSourceId)
                                               .value(QStringLiteral("extra")).toObject()).isValid();
            if (!droppedSourceId.isEmpty()) {
                QString removeError;
                viewportRemoved = removeSourcesFromBin({droppedSourceId}, false, &removeError)
                    && sourceById(droppedSourceId).isEmpty() && QFileInfo::exists(copyPath);
            }
            QFile::remove(copyPath);
        }
        // Removing a used source needs allowUsed; it lifts the clips in the
        // same transaction and undo restores both clips and the bin source.
        QString warnError;
        removeWarnOk = !removeSourcesFromBin({QStringLiteral("s-blue")}, false, &warnError)
            && warnError.contains(QStringLiteral("used by"))
            && !sourceById(QStringLiteral("s-blue")).isEmpty();
        QString usedError;
        const bool usedRemoved = removeSourcesFromBin({QStringLiteral("s-blue")}, true, &usedError)
            && sourceById(QStringLiteral("s-blue")).isEmpty();
        undo();
        removeUsedOk = usedRemoved && !sourceById(QStringLiteral("s-blue")).isEmpty()
            && sourceUsageCount(QStringLiteral("s-blue")) > 0;
        // Removing an unused import succeeds and leaves its media file intact.
        QString unusedError;
        const bool unusedRemoved = removeSourcesFromBin({libraryImportId}, false, &unusedError)
            && sourceById(libraryImportId).isEmpty() && QFileInfo::exists(importPath);
        libraryViewportDropOk = viewportImported && viewportRemoved;
        libraryRemoveUsedOk = removeWarnOk && removeUsedOk && unusedRemoved;
        Q_UNUSED(unusedError);

        setLibrarySortMode(savedSort);
        setLibraryUnusedOnly(savedUnused);
        setLibrarySearch(QString());
        setViewerMode(false);
        m_timeline->setPlayhead(savedPlayhead);
        onPlayheadChanged(savedPlayhead);
        selectClipAt(savedPlayhead);
        updateActions();
        updateStatusBar();
        // Leave the archive-restored session open, as it was before this block.
        QString libraryRestoreError;
        openSession(archiveSessionDir, &libraryRestoreError);
        Q_UNUSED(libraryRestoreError);
    }

    // QoL Batch D: shell QoL — layout persistence, panel focus, timecode
    // focus and relative input, named undo/redo, shortcut overlay, recent
    // commands, per-type import folders, save state, recent menu, dirty prompt,
    // quick snapshot toast and dropped project files.
    bool layoutRoundtripOk = false;
    bool panelFocusOk = false;
    bool timecodeFocusOk = false;
    bool relativeTimecodeOk = false;
    bool undoLabelOk = false;
    bool shortcutOverlayOk = false;
    bool paletteRecentOk = false;
    bool importDirOk = false;
    bool saveStateOk = false;
    bool recentMenuOk = false;
    bool dirtyPromptOk = false;
    bool quickSnapshotOk = false;
    bool editorDropOk = false;
    {
        QSettings settings;
        const auto restoreValue = [&settings](const QString &key, bool had, const QVariant &value) {
            if (had) {
                settings.setValue(key, value);
            } else {
                settings.remove(key);
            }
        };

        // Window geometry, dock state and Inspector tab survive a round trip.
        {
            const QStringList layoutKeys{
                QStringLiteral("layout/windowGeometry"),
                QStringLiteral("layout/windowState"),
                QStringLiteral("layout/inspectorTab"),
            };
            QHash<QString, bool> layoutHad;
            QHash<QString, QVariant> layoutOld;
            for (const QString &key : layoutKeys) {
                layoutHad.insert(key, settings.contains(key));
                layoutOld.insert(key, settings.value(key));
            }
            const QByteArray windowGeometryBefore = saveGeometry();
            const int inspectorTabBefore = m_inspectorTabs ? m_inspectorTabs->currentIndex() : -1;
            saveWindowLayout();
            const bool layoutKeysSaved = settings.contains(layoutKeys.at(0))
                && settings.contains(layoutKeys.at(1))
                && settings.contains(layoutKeys.at(2));
            if (m_inspectorTabs && m_inspectorTabs->count() > 1) {
                m_inspectorTabs->setCurrentIndex((inspectorTabBefore + 1) % m_inspectorTabs->count());
            }
            const bool layoutRestored = restoreWindowLayout();
            layoutRoundtripOk = layoutKeysSaved && layoutRestored && m_inspectorTabs
                && m_inspectorTabs->currentIndex() == inspectorTabBefore;
            for (const QString &key : layoutKeys) {
                restoreValue(key, layoutHad.value(key), layoutOld.value(key));
            }
            settings.sync();
            restoreGeometry(windowGeometryBefore);
            if (m_inspectorTabs) {
                m_inspectorTabs->setCurrentIndex(inspectorTabBefore);
            }
        }

        // Ctrl+1..4 focus and highlight one panel at a time; "none" clears it.
        if (m_libraryPanel && m_viewerPanel && m_timelineHost && m_inspectorTabs
            && m_actFocusLibrary && m_actFocusViewer && m_actFocusTimeline && m_actFocusInspector
            && m_actFocusLibrary->shortcut() == QKeySequence(QStringLiteral("Ctrl+1"))
            && m_actFocusViewer->shortcut() == QKeySequence(QStringLiteral("Ctrl+2"))
            && m_actFocusTimeline->shortcut() == QKeySequence(QStringLiteral("Ctrl+3"))
            && m_actFocusInspector->shortcut() == QKeySequence(QStringLiteral("Ctrl+4"))) {
            bool ok = true;
            focusPanel(QStringLiteral("library"));
            ok = ok && m_libraryPanel->property("panelFocus").toBool()
                && !m_viewerPanel->property("panelFocus").toBool();
            m_actFocusViewer->trigger();
            ok = ok && m_viewerPanel->property("panelFocus").toBool()
                && !m_libraryPanel->property("panelFocus").toBool();
            m_actFocusTimeline->trigger();
            ok = ok && m_timelineHost->property("panelFocus").toBool()
                && !m_viewerPanel->property("panelFocus").toBool();
            m_actFocusInspector->trigger();
            ok = ok && m_inspectorTabs->property("panelFocus").toBool()
                && !m_timelineHost->property("panelFocus").toBool();
            focusPanel(QStringLiteral("none"));
            ok = ok && !m_libraryPanel->property("panelFocus").toBool()
                && !m_viewerPanel->property("panelFocus").toBool()
                && !m_timelineHost->property("panelFocus").toBool()
                && !m_inspectorTabs->property("panelFocus").toBool();
            panelFocusOk = ok;
        }

        // Ctrl+G focuses the timecode field and Escape returns to the timeline.
        if (m_actFocusTimecode && m_timecodeEdit && m_timeline) {
            m_timeline->setFocus(Qt::OtherFocusReason);
            m_actFocusTimecode->trigger();
            const bool focused = focusWidget() == m_timecodeEdit;
            QKeyEvent escapeEvent(QEvent::KeyPress, Qt::Key_Escape, Qt::NoModifier);
            QCoreApplication::sendEvent(m_timecodeEdit, &escapeEvent);
            QWidget *afterEscape = focusWidget();
            const bool backOnTimeline = afterEscape == m_timeline
                || (afterEscape && m_timeline->isAncestorOf(afterEscape));
            timecodeFocusOk = focused && backOnTimeline;
        }

        // Signed offsets move relative to the playhead; plain "1:12" stays absolute.
        {
            const double fps = projectFps();
            const int rate = Timecode::nominalFps(fps);
            const int maxFrame = qMax(0, m_status.value(QStringLiteral("duration_frames")).toInt());
            const int base = qMin(maxFrame, rate * 2 + 5);
            m_playhead = base;
            m_timeline->setPlayhead(base);
            onPlayheadChanged(base);
            int expected = qBound(0, base + 10, maxFrame);
            bool ok = gotoTimecode(QStringLiteral("+10f")) && m_playhead == expected;
            expected = qBound(0, expected - rate * 2, maxFrame);
            ok = ok && gotoTimecode(QStringLiteral("-2s")) && m_playhead == expected;
            expected = qBound(0, expected + rate + 12, maxFrame);
            ok = ok && gotoTimecode(QStringLiteral("+1:12")) && m_playhead == expected;
            ok = ok && !Timecode::parseRelative(QStringLiteral("1:12"), fps, nullptr);
            relativeTimecodeOk = ok;
        }

        // Undo and Redo menu entries name the transaction they act on.
        {
            QJsonObject marker;
            marker.insert(QStringLiteral("id"), QStringLiteral("smoke-undo-label"));
            marker.insert(QStringLiteral("frame"), 1);
            marker.insert(QStringLiteral("text"), QStringLiteral("Undo label"));
            const QJsonArray operations{QJsonObject{
                {QStringLiteral("op"), QStringLiteral("add_marker")},
                {QStringLiteral("marker"), marker},
            }};
            QString undoEditError;
            const bool committed = commitOperations(QStringLiteral("smoke undo label"),
                                                    operations, &undoEditError);
            const bool namedUndo = committed && m_actUndo
                && m_actUndo->text() == QStringLiteral("Undo smoke undo label");
            undo();
            const bool namedRedo = m_actRedo
                && m_actRedo->text() == QStringLiteral("Redo smoke undo label");
            redo();
            const bool namedAgain = m_actUndo
                && m_actUndo->text() == QStringLiteral("Undo smoke undo label");
            undo();
            undoLabelOk = namedUndo && namedRedo && namedAgain;
        }

        // "?" lists the focused panel's shortcuts; any key dismisses it.
        if (m_timeline && m_shortcutOverlay && m_shortcutOverlayTitle && m_shortcutOverlayList) {
            m_timeline->setFocus(Qt::OtherFocusReason);
            hidePanelShortcutOverlay();
            QKeyEvent questionEvent(QEvent::KeyPress, Qt::Key_Question, Qt::NoModifier,
                                    QStringLiteral("?"));
            QCoreApplication::sendEvent(m_timeline, &questionEvent);
            const bool overlayShown = !m_shortcutOverlay->isHidden()
                && m_shortcutOverlayTitle->text().contains(QStringLiteral("Timeline"))
                && !m_shortcutOverlayList->text().trimmed().isEmpty();
            QKeyEvent dismissEvent(QEvent::KeyPress, Qt::Key_A, Qt::NoModifier, QStringLiteral("a"));
            QCoreApplication::sendEvent(m_timeline, &dismissEvent);
            shortcutOverlayOk = overlayShown && m_shortcutOverlay->isHidden();
        }

        // Recent commands float to the top of an empty palette; typing still searches.
        {
            const bool hadRecent = settings.contains(QStringLiteral("commands/recent"));
            const QVariant oldRecent = settings.value(QStringLiteral("commands/recent"));
            const QStringList recentBefore = m_recentCommands;
            recordRecentCommand(QStringLiteral("view.dark_theme"));
            recordRecentCommand(QStringLiteral("file.render"));
            CommandPaletteDialog recentPalette(m_commands, this);
            recentPalette.setRecentIds(m_recentCommands);
            const bool firstRecent = m_recentCommands.value(0) == QStringLiteral("file.render")
                && recentPalette.recentIds().value(0) == QStringLiteral("file.render")
                && recentPalette.selectedId() == QStringLiteral("file.render");
            recentPalette.setFilter(QStringLiteral("dark theme"));
            const bool filteredSearch = recentPalette.selectedId() == QStringLiteral("view.dark_theme");
            paletteRecentOk = firstRecent && filteredSearch;
            m_recentCommands = recentBefore;
            restoreValue(QStringLiteral("commands/recent"), hadRecent, oldRecent);
            settings.sync();
        }

        // Each import type keeps its own last folder.
        {
            const QString folderA = QDir(m_session.sessionDir()).filePath(QStringLiteral("smoke-import-media"));
            const QString folderB = QDir(m_session.sessionDir()).filePath(QStringLiteral("smoke-import-edl"));
            QDir().mkpath(folderA);
            QDir().mkpath(folderB);
            const QString mediaKey = QStringLiteral("import/mediaDir");
            const QString edlKey = QStringLiteral("import/edlDir");
            const bool hadMedia = settings.contains(mediaKey);
            const bool hadEdl = settings.contains(edlKey);
            const QVariant oldMedia = settings.value(mediaKey);
            const QVariant oldEdl = settings.value(edlKey);
            rememberImportDir(QStringLiteral("media"), QDir(folderA).filePath(QStringLiteral("clip.mp4")));
            rememberImportDir(QStringLiteral("edl"), QDir(folderB).filePath(QStringLiteral("cut.edl")));
            const bool separated = QDir(importDir(QStringLiteral("media"))).absolutePath().compare(
                                       QDir(folderA).absolutePath(), Qt::CaseInsensitive) == 0
                && QDir(importDir(QStringLiteral("edl"))).absolutePath().compare(
                       QDir(folderB).absolutePath(), Qt::CaseInsensitive) == 0;
            importDirOk = separated;
            restoreValue(mediaKey, hadMedia, oldMedia);
            restoreValue(edlKey, hadEdl, oldEdl);
            settings.sync();
            if (separated) {
                QDir(folderA).removeRecursively();
                QDir(folderB).removeRecursively();
            }
        }

        // Status bar shows autosave and save times, with the file path in the tooltip.
        {
            m_lastSaveTime.clear();
            m_lastAutosaveTime.clear();
            updateSaveStateLabel();
            const bool notSavedLabel = m_lblSaveState
                && m_lblSaveState->text() == QStringLiteral("not saved yet");
            const bool autosaved = autosaveNow();
            const bool autosaveLabel = m_lblSaveState && !m_lastAutosaveTime.isEmpty()
                && m_lblSaveState->text().contains(QStringLiteral("autosave "))
                && m_lblSaveState->toolTip().contains(QStringLiteral("Last autosave"));
            // Save to a separate file: the status project path is the session's
            // base snapshot, which must stay untouched for journal replay.
            const QString saveOut =
                QDir(m_session.sessionDir()).filePath(QStringLiteral("smoke-save-state.kdenlive"));
            QString saveError;
            const bool saved = saveProjectTo(saveOut, &saveError)
                && QFileInfo::exists(saveOut);
            if (saved) {
                QFile::remove(saveOut);
            }
            const bool savedLabel = saved && !m_lastSaveTime.isEmpty() && m_lblSaveState
                && m_lblSaveState->text().contains(QStringLiteral("saved "))
                && m_lblSaveState->toolTip().contains(QStringLiteral("Last save:"));
            saveStateOk = notSavedLabel && autosaved && autosaveLabel && savedLabel;
        }

        // Reopen Recent lists existing sessions and shows a placeholder when empty.
        if (m_recentMenu) {
            const QString recentsKey = QStringLiteral("launcher/recents");
            const bool hadRecents = settings.contains(recentsKey);
            const QVariant oldRecents = settings.value(recentsKey);
            const QString currentDir = m_session.sessionDir();
            Launcher::addRecent(QStringLiteral("Smoke Recent"), currentDir, QStringLiteral("session"));
            rebuildRecentMenu();
            bool foundRecent = false;
            for (QAction *action : m_recentMenu->actions()) {
                if (action->text() == QStringLiteral("Smoke Recent")
                    && action->toolTip() == currentDir) {
                    foundRecent = true;
                }
            }
            Launcher::saveRecents(QList<RecentProject>());
            rebuildRecentMenu();
            const QList<QAction *> emptyActions = m_recentMenu->actions();
            const bool placeholder = emptyActions.size() == 1
                && emptyActions.first()->text() == QStringLiteral("No recent projects")
                && !emptyActions.first()->isEnabled();
            restoreValue(recentsKey, hadRecents, oldRecents);
            settings.sync();
            rebuildRecentMenu();
            recentMenuOk = foundRecent && placeholder;
        }

        dirtyPromptOk = !sessionDisplayName().isEmpty()
            && closePromptText()
                   == QStringLiteral("Save changes to \"%1\" before closing?")
                          .arg(sessionDisplayName());

        // Quick snapshot: empty name field falls back to a timestamped name and
        // the toast names the snapshot; Ctrl+Shift+V is the shortcut.
        if (m_snapshotName && m_snapshotNote) {
            m_snapshotName->clear();
            m_snapshotNote->clear();
            QString savedSnapshotName;
            QString snapshotError;
            const bool savedSnap = saveQuickSnapshot(&savedSnapshotName, &snapshotError);
            bool snapshotListed = false;
            for (const QJsonValue &value : m_snapshots) {
                if (value.toObject().value(QStringLiteral("name")).toString() == savedSnapshotName) {
                    snapshotListed = true;
                }
            }
            const bool toastShown = m_toast && !m_toast->isHidden()
                && m_toastTitle && m_toastTitle->text() == QStringLiteral("Snapshot saved")
                && m_toastDetail && m_toastDetail->text() == savedSnapshotName
                && m_toastTimer.isActive();
            quickSnapshotOk = savedSnap
                && savedSnapshotName.startsWith(QStringLiteral("snapshot-"))
                && snapshotListed && toastShown && m_actSnapshot
                && m_actSnapshot->shortcut() == QKeySequence(QStringLiteral("Ctrl+Shift+V"));
        }

        // Dropping a .kdenlive project on the editor opens it as a new session;
        // then return to the archive-restored session this smoke block started on.
        {
            const QString sessionBeforeDrop = m_session.sessionDir();
            const QString projectPath = m_status.value(QStringLiteral("project")).toString();
            const bool dropped = QFileInfo::exists(projectPath)
                && handleDroppedUrls({QUrl::fromLocalFile(projectPath)});
            const QString droppedSession = m_session.sessionDir();
            const bool openedDropped = dropped && !droppedSession.isEmpty()
                && droppedSession != sessionBeforeDrop
                && !m_status.value(QStringLiteral("revision")).isUndefined();
            bool backAgain = false;
            if (openedDropped) {
                QString reopenError;
                backAgain = openSession(sessionBeforeDrop, &reopenError);
                if (backAgain) {
                    QDir(droppedSession).removeRecursively();
                }
            }
            editorDropOk = openedDropped && backAgain
                && m_session.sessionDir() == sessionBeforeDrop;
        }
    }

    // QoL Batch E: Inspector and viewer preview QoL - attribute copy/paste,
    // parameter resets, preset hover previews, keyframe navigation, slider
    // modifiers, numeric entry, debounced live previews, collapsible Clip
    // sections and a reopen check.
    bool pasteAttributesOk = false;
    bool resetParamOk = false;
    bool presetHoverOk = false;
    bool keyframeNavOk = false;
    bool sliderModifiersOk = false;
    bool liveDragDebounceOk = false;
    bool clipSectionCollapseOk = false;
    bool inspectorReopenOk = false;
    {
        const auto nearly = [](double a, double b, double tolerance = 1e-6) {
            return qAbs(a - b) <= tolerance;
        };
        const auto tripleIs = [&nearly](const QJsonValue &value, double a, double b, double c) {
            const QJsonArray arr = value.toArray();
            return arr.size() == 3 && nearly(arr.at(0).toDouble(), a) && nearly(arr.at(1).toDouble(), b)
                && nearly(arr.at(2).toDouble(), c);
        };
        const auto motionIs = [&nearly](const QJsonObject &motion, double zoom, double cx, double cy) {
            return nearly(motion.value(QStringLiteral("zoom")).toDouble(1.0), zoom, 1e-3)
                && nearly(motion.value(QStringLiteral("center_x")).toDouble(0.5), cx, 1e-3)
                && nearly(motion.value(QStringLiteral("center_y")).toDouble(0.5), cy, 1e-3);
        };
        const auto makeClip = [](const QString &id, int start) {
            return QJsonObject{
                {QStringLiteral("id"), id},
                {QStringLiteral("source_id"), QStringLiteral("s-blue")},
                {QStringLiteral("resource"), QJsonValue::Null},
                {QStringLiteral("start"), start},
                {QStringLiteral("duration"), 5},
                {QStringLiteral("source_in"), 0},
                {QStringLiteral("speed"), 1.0},
                {QStringLiteral("effects"), QJsonArray()},
                {QStringLiteral("label"), QJsonValue::Null},
                {QStringLiteral("color"), QJsonValue::Null},
            };
        };
        const QJsonObject gradeIn{
            {QStringLiteral("lift"), QJsonArray{0.1, 0.05, 0.02}},
            {QStringLiteral("gamma"), QJsonArray{1.1, 1.0, 1.0}},
            {QStringLiteral("gain"), QJsonArray{1.1, 1.0, 1.0}},
        };
        const QJsonObject motionIn{
            {QStringLiteral("zoom"), 1.5},
            {QStringLiteral("center_x"), 0.4},
            {QStringLiteral("center_y"), 0.6},
        };
        const QJsonObject neutralGrade{
            {QStringLiteral("lift"), QJsonArray{0.0, 0.0, 0.0}},
            {QStringLiteral("gamma"), QJsonArray{1.0, 1.0, 1.0}},
            {QStringLiteral("gain"), QJsonArray{1.0, 1.0, 1.0}},
        };
        const QJsonArray levelKeyframes{
            QJsonObject{{QStringLiteral("frame"), 0}, {QStringLiteral("value"), 1.0},
                        {QStringLiteral("interpolation"), QStringLiteral("linear")}},
            QJsonObject{{QStringLiteral("frame"), 3}, {QStringLiteral("value"), 1.5},
                        {QStringLiteral("interpolation"), QStringLiteral("linear")}},
        };

        QJsonArray addOps;
        addOps.append(QJsonObject{{QStringLiteral("op"), QStringLiteral("add_clip")},
                                  {QStringLiteral("track_id"), QStringLiteral("v2")},
                                  {QStringLiteral("clip"), makeClip(QStringLiteral("qe-src"), 20)}});
        addOps.append(QJsonObject{{QStringLiteral("op"), QStringLiteral("add_clip")},
                                  {QStringLiteral("track_id"), QStringLiteral("v2")},
                                  {QStringLiteral("clip"), makeClip(QStringLiteral("qe-dst"), 25)}});
        QString setupError;
        const bool setupClips = commitOperations(QStringLiteral("smoke inspector clips"), addOps, &setupError);
        m_playhead = 22;
        m_timeline->setPlayhead(22);
        onPlayheadChanged(22);
        m_previewTimer.stop();

        // Copy attributes from one clip and paste chosen groups onto another,
        // undo and redo; the paste dialog reports unavailable groups.
        {
            onClipSelected(QStringLiteral("v2"), QStringLiteral("qe-src"));
            const bool gradeSet = applySetClipGrade(QStringLiteral("v2"), QStringLiteral("qe-src"), gradeIn);
            const bool motionSet = applySetClipMotion(QStringLiteral("v2"), QStringLiteral("qe-src"), motionIn);
            applyAddEffect(QStringLiteral("v2"), QStringLiteral("qe-src"), QStringLiteral("brightness"),
                           QJsonObject(), false, QStringLiteral("level"), levelKeyframes);
            QString copyError;
            const bool copied = copySelectedClipAttributes(&copyError);
            const QJsonObject attrs = m_copiedAttributes;
            bool copiedEffectOk = false;
            const QJsonArray copiedEffects = attrs.value(QStringLiteral("effects")).toArray();
            if (copiedEffects.size() == 1) {
                const QJsonObject fx = copiedEffects.at(0).toObject();
                copiedEffectOk = fx.value(QStringLiteral("service")).toString() == QStringLiteral("brightness")
                    && fx.value(QStringLiteral("keyframe_param")).toString() == QStringLiteral("level")
                    && fx.value(QStringLiteral("keyframes")).toArray().size() == 2;
            }
            const bool copiedOk = copied && gradeSet && motionSet && copiedEffectOk
                && attrs.value(QStringLiteral("source")).toString() == QStringLiteral("qe-src on v2")
                && attrs.value(QStringLiteral("grade")).toObject() == gradeIn
                && motionIs(attrs.value(QStringLiteral("motion")).toObject(), 1.5, 0.4, 0.6)
                && !attrs.contains(QStringLiteral("lut")) && !attrs.contains(QStringLiteral("speed"));
            onClipSelected(QStringLiteral("v2"), QStringLiteral("qe-dst"));
            const int revBeforePaste = m_status.value(QStringLiteral("revision")).toInt();
            QString pasteError;
            const bool pasted = pasteClipAttributesToSelected(
                QJsonObject{{QStringLiteral("grade"), true}, {QStringLiteral("motion"), true}}, &pasteError);
            const int revAfterPaste = m_status.value(QStringLiteral("revision")).toInt();
            QJsonObject dstClip = findClip(QStringLiteral("v2"), QStringLiteral("qe-dst"));
            const bool pastedOk = pasted && revAfterPaste == revBeforePaste + 1
                && colorGradeOfClip(dstClip) == gradeIn
                && motionIs(motionOfClip(dstClip), 1.5, 0.4, 0.6)
                && nearly(dstClip.value(QStringLiteral("speed")).toDouble(1.0), 1.0)
                && dstClip.value(QStringLiteral("effects")).toArray().size() == 2;
            undo();
            dstClip = findClip(QStringLiteral("v2"), QStringLiteral("qe-dst"));
            const bool undoneOk = colorGradeOfClip(dstClip) == neutralGrade
                && motionIs(motionOfClip(dstClip), 1.0, 0.5, 0.5)
                && dstClip.value(QStringLiteral("effects")).toArray().isEmpty();
            redo();
            m_previewTimer.stop();
            dstClip = findClip(QStringLiteral("v2"), QStringLiteral("qe-dst"));
            const bool redoneOk = colorGradeOfClip(dstClip) == gradeIn
                && motionIs(motionOfClip(dstClip), 1.5, 0.4, 0.6);
            PasteAttributesDialog pasteDialog(QStringLiteral("qe-src on v2"), m_copiedAttributes, this);
            const bool availableOk = pasteDialog.availableGroups()
                    == QStringList({QStringLiteral("effects"), QStringLiteral("grade"),
                                    QStringLiteral("motion")})
                && pasteDialog.option(QStringLiteral("effects"))
                && pasteDialog.option(QStringLiteral("grade"))
                && pasteDialog.option(QStringLiteral("motion"))
                && !pasteDialog.option(QStringLiteral("lut")) && !pasteDialog.option(QStringLiteral("speed"));
            QCheckBox *lutBox = pasteDialog.findChild<QCheckBox *>(QStringLiteral("pasteAttr_lut"));
            QCheckBox *speedBox = pasteDialog.findChild<QCheckBox *>(QStringLiteral("pasteAttr_speed"));
            pasteDialog.setOption(QStringLiteral("effects"), false);
            pasteDialog.setOption(QStringLiteral("grade"), false);
            pasteDialog.setOption(QStringLiteral("motion"), false);
            const QString emptyError = pasteDialog.validate();
            QLabel *attrError = pasteDialog.findChild<QLabel *>(QStringLiteral("pasteAttributesError"));
            const bool errorShown = emptyError == QStringLiteral("Choose at least one attribute to paste.")
                && attrError && attrError->text() == emptyError;
            pasteDialog.setOption(QStringLiteral("lut"), true);
            const bool ignoredLut = !pasteDialog.option(QStringLiteral("lut"))
                && pasteDialog.options().isEmpty();
            pasteDialog.setOption(QStringLiteral("grade"), true);
            const QString validError = pasteDialog.validate();
            const QJsonObject chosen = pasteDialog.options();
            const bool dialogOk = availableOk && lutBox && !lutBox->isEnabled()
                && speedBox && !speedBox->isEnabled() && errorShown && ignoredLut
                && validError.isEmpty() && chosen.size() == 1
                && chosen.value(QStringLiteral("grade")).toBool()
                && attrError && attrError->text().isEmpty();
            pasteAttributesOk = setupClips && copiedOk && pastedOk && undoneOk && redoneOk && dialogOk;
        }

        // Reset a single channel, a row, the whole grade/motion and speed; the
        // reset buttons do the same and sync the spin boxes.
        {
            onClipSelected(QStringLiteral("v2"), QStringLiteral("qe-src"));
            const bool r1 = resetInspectorParam(QStringLiteral("lift.r"));
            QJsonObject grade = colorGradeOfClip(findClip(QStringLiteral("v2"), QStringLiteral("qe-src")));
            const bool ok1 = r1 && tripleIs(grade.value(QStringLiteral("lift")), 0.0, 0.05, 0.02)
                && tripleIs(grade.value(QStringLiteral("gamma")), 1.1, 1.0, 1.0)
                && tripleIs(grade.value(QStringLiteral("gain")), 1.1, 1.0, 1.0);
            const bool r2 = resetInspectorParam(QStringLiteral("gamma"));
            grade = colorGradeOfClip(findClip(QStringLiteral("v2"), QStringLiteral("qe-src")));
            const bool ok2 = r2 && tripleIs(grade.value(QStringLiteral("gamma")), 1.0, 1.0, 1.0)
                && tripleIs(grade.value(QStringLiteral("gain")), 1.1, 1.0, 1.0)
                && tripleIs(grade.value(QStringLiteral("lift")), 0.0, 0.05, 0.02);
            const bool r3 = resetInspectorParam(QStringLiteral("grade"));
            grade = colorGradeOfClip(findClip(QStringLiteral("v2"), QStringLiteral("qe-src")));
            const bool ok3 = r3 && grade == neutralGrade;
            const bool r4 = resetInspectorParam(QStringLiteral("zoom"));
            const bool ok4 = r4 && motionIs(motionOfClip(findClip(QStringLiteral("v2"), QStringLiteral("qe-src"))),
                                            1.0, 0.4, 0.6);
            const bool r5 = resetInspectorParam(QStringLiteral("motion"));
            const bool ok5 = r5 && motionIs(motionOfClip(findClip(QStringLiteral("v2"), QStringLiteral("qe-src"))),
                                            1.0, 0.5, 0.5);
            const bool reapplied = applySetClipGrade(QStringLiteral("v2"), QStringLiteral("qe-src"), gradeIn)
                && applySetClipMotion(QStringLiteral("v2"), QStringLiteral("qe-src"), motionIn);
            if (m_colorReset) {
                m_colorReset->click();
            }
            if (m_motionReset) {
                m_motionReset->click();
            }
            const bool controlsOk = m_colorReset && m_motionReset
                && colorGradeOfClip(findClip(QStringLiteral("v2"), QStringLiteral("qe-src"))) == neutralGrade
                && motionIs(motionOfClip(findClip(QStringLiteral("v2"), QStringLiteral("qe-src"))), 1.0, 0.5, 0.5)
                && m_colorLift[0] && nearly(m_colorLift[0]->value(), 0.0)
                && m_colorGamma[0] && nearly(m_colorGamma[0]->value(), 1.0)
                && m_colorGain[0] && nearly(m_colorGain[0]->value(), 1.0)
                && m_motionZoom && nearly(m_motionZoom->value(), 1.0)
                && m_motionCenterX && nearly(m_motionCenterX->value(), 0.5)
                && m_motionCenterY && nearly(m_motionCenterY->value(), 0.5);
            onClipSelected(QStringLiteral("v2"), QStringLiteral("qe-dst"));
            const bool speedSet = applySetClipSpeed(QStringLiteral("v2"), QStringLiteral("qe-dst"), 1.5);
            const double speedMid = findClip(QStringLiteral("v2"), QStringLiteral("qe-dst"))
                                        .value(QStringLiteral("speed")).toDouble();
            const bool speedReset = resetInspectorParam(QStringLiteral("speed"));
            const QJsonObject dst = findClip(QStringLiteral("v2"), QStringLiteral("qe-dst"));
            const bool ok7 = speedSet && nearly(speedMid, 1.5) && speedReset
                && nearly(dst.value(QStringLiteral("speed")).toDouble(), 1.0)
                && m_clipSpeed && nearly(m_clipSpeed->value(), 1.0);
            resetParamOk = setupClips && ok1 && ok2 && ok3 && ok4 && ok5 && reapplied
                && controlsOk && ok7;
        }

        // Preset hover previews render through the host without committing;
        // clearing restores the committed frame, and a commit clears hover.
        {
            onClipSelected(QStringLiteral("v2"), QStringLiteral("qe-src"));
            clearPresetHoverPreview();
            const int revBeforeHover = m_status.value(QStringLiteral("revision")).toInt();
            const bool colorHover = previewColorPresetHover(QStringLiteral("warm"))
                && hoverPreviewActive() && hoverPreviewKey() == QStringLiteral("color:warm");
            const bool motionHover = previewMotionPresetHover(QStringLiteral("zoom-in"))
                && hoverPreviewActive() && hoverPreviewKey() == QStringLiteral("motion:zoom-in");
            EffectDialog hoverDialog(QStringLiteral("clip qe-src on v2"), QJsonObject(), false, this);
            connect(&hoverDialog, &EffectDialog::presetHovered, this,
                    [this](const QString &service, const QJsonObject &params) {
                        previewEffectPresetHover(service, params);
                    });
            connect(&hoverDialog, &EffectDialog::presetHoverCleared, this,
                    [this] { clearPresetHoverPreview(); });
            const bool presets = hoverDialog.presetCount() >= 3;
            const bool effectHovered = hoverDialog.hoverPresetAt(0);
            const bool effectState = hoverDialog.hasHoverPreview()
                && hoverDialog.previewService() == QStringLiteral("brightness")
                && nearly(hoverDialog.previewParams().value(QStringLiteral("level")).toDouble(), 1.0);
            const QString compact = QString::fromUtf8(
                QJsonDocument(hoverDialog.previewParams()).toJson(QJsonDocument::Compact));
            const bool effectKey = hoverPreviewActive()
                && hoverPreviewKey() == QStringLiteral("effect:brightness:%1").arg(compact)
                && compact.contains(QStringLiteral("\"level\""));
            hoverDialog.clearPresetHoverForTest();
            const bool cleared = !hoverDialog.hasHoverPreview() && !hoverPreviewActive()
                && hoverPreviewKey().isEmpty();
            const bool customHover = !hoverDialog.hoverPresetAt(2) && !hoverDialog.hasHoverPreview()
                && !hoverPreviewActive();
            EffectDialog editDialog(QStringLiteral("clip qe-src on v2"), QJsonObject(), true, this);
            const bool editNoHover = !editDialog.hoverPresetAt(0) && !editDialog.hasHoverPreview();
            const bool hoverUnchanged = m_status.value(QStringLiteral("revision")).toInt() == revBeforeHover;
            // The viewer shows the committed frame once any commit lands.
            const bool rehover = previewColorPresetHover(QStringLiteral("cool")) && hoverPreviewActive();
            QJsonObject marker;
            marker.insert(QStringLiteral("id"), QStringLiteral("smoke-hover-clear"));
            marker.insert(QStringLiteral("frame"), 2);
            marker.insert(QStringLiteral("text"), QStringLiteral("Hover clear"));
            QString markerError;
            const bool marked = commitOperations(
                QStringLiteral("smoke hover clear"),
                QJsonArray{QJsonObject{{QStringLiteral("op"), QStringLiteral("add_marker")},
                                       {QStringLiteral("marker"), marker}}},
                &markerError);
            const bool clearedByCommit = marked && !hoverPreviewActive() && hoverPreviewKey().isEmpty();
            if (marked) {
                undo();
                m_previewTimer.stop();
            }
            presetHoverOk = setupClips && colorHover && motionHover && presets && effectHovered
                && effectState && effectKey && cleared && customHover && editNoHover
                && hoverUnchanged && rehover && clearedByCommit;
        }

        // Keyframe stepping, wrapping, removal and arrow keys.
        {
            onClipSelected(QStringLiteral("v2"), QStringLiteral("qe-src"));
            int comboIndex = -1;
            for (int i = 0; i < m_kfEffectCombo->count(); ++i) {
                const QJsonObject data = m_kfEffectCombo->itemData(i).toJsonObject();
                if (data.value(QStringLiteral("param")).toString() == QStringLiteral("level")
                    && m_kfEffectCombo->itemText(i).contains(QStringLiteral("brightness"))) {
                    comboIndex = i;
                    break;
                }
            }
            bool ok = comboIndex >= 0;
            if (ok) {
                m_kfEffectCombo->setCurrentIndex(comboIndex);
                loadKeyframeEffect();
                ok = m_kfGraph->pointCount() == 2 && m_kfGraph->selectedIndex() == 0
                    && m_kfCount->text() == QStringLiteral("1 of 2 selected")
                    && m_kfPrev->isEnabled() && m_kfNext->isEnabled() && m_kfRemove->isEnabled();
                m_kfNext->click();
                ok = ok && m_kfGraph->selectedIndex() == 1
                    && m_kfCount->text() == QStringLiteral("2 of 2 selected");
                m_kfNext->click();
                ok = ok && m_kfGraph->selectedIndex() == 0
                    && m_kfCount->text() == QStringLiteral("1 of 2 selected");
                m_kfPrev->click();
                ok = ok && m_kfGraph->selectedIndex() == 1
                    && m_kfCount->text() == QStringLiteral("2 of 2 selected");
                m_kfRemove->click();
                ok = ok && m_kfGraph->pointCount() == 1 && m_kfGraph->selectedIndex() == 0
                    && m_kfCount->text() == QStringLiteral("1 of 1 selected")
                    && !m_kfRemove->isEnabled();
                loadKeyframeEffect();
                ok = ok && m_kfGraph->pointCount() == 2 && m_kfGraph->selectedIndex() == 0;
                QKeyEvent rightEvent(QEvent::KeyPress, Qt::Key_Right, Qt::NoModifier);
                QCoreApplication::sendEvent(m_kfGraph, &rightEvent);
                ok = ok && m_kfGraph->selectedIndex() == 1;
                QKeyEvent leftEvent(QEvent::KeyPress, Qt::Key_Left, Qt::NoModifier);
                QCoreApplication::sendEvent(m_kfGraph, &leftEvent);
                ok = ok && m_kfGraph->selectedIndex() == 0
                    && m_kfCount->text() == QStringLiteral("1 of 2 selected");
            }
            keyframeNavOk = setupClips && ok;
        }

        // Slider drag and step previews honour Shift (fine) and Ctrl (coarse);
        // the numeric entry dialog clamps typed values to its range.
        {
            ParamSlider *slider = m_colorLiftSlider[0];
            bool ok = false;
            if (slider) {
                ok = nearly(slider->minimum(), -1.0) && nearly(slider->maximum(), 1.0)
                    && nearly(slider->step(), 0.01);
                ok = ok && nearly(slider->previewDrag(0.0, 0.05, Qt::NoModifier), 0.1)
                    && nearly(slider->previewDrag(0.0, 0.05, Qt::ShiftModifier), 0.01)
                    && nearly(slider->previewDrag(0.0, 0.05, Qt::ControlModifier), 1.0)
                    && nearly(slider->previewStep(0.0, 1, Qt::NoModifier), 0.01)
                    && nearly(slider->previewStep(0.0, 1, Qt::ShiftModifier), 0.001)
                    && nearly(slider->previewStep(0.0, 1, Qt::ControlModifier), 0.1)
                    && nearly(slider->previewStep(0.0, -1, Qt::NoModifier), -0.01);
            }
            NumericEntryDialog numeric(QStringLiteral("Enter Value"), QStringLiteral("Lift R"), 0.25,
                                       -1.0, 1.0, 0.01, 2, this);
            QDoubleSpinBox *spin = numeric.findChild<QDoubleSpinBox *>(QStringLiteral("numericEntrySpin"));
            bool numericOk = spin && nearly(spin->value(), 0.25);
            if (numericOk) {
                spin->setValue(0.42);
                numericOk = nearly(numeric.value(), 0.42);
                spin->setValue(7.0);
                numericOk = numericOk && nearly(numeric.value(), 1.0);
                spin->setValue(-9.0);
                numericOk = numericOk && nearly(numeric.value(), -1.0);
            }
            sliderModifiersOk = ok && numericOk;
        }

        // Inspector commits are debounced, live previews render without
        // committing, and the flush writes the committed value once.
        {
            onClipSelected(QStringLiteral("v2"), QStringLiteral("qe-src"));
            clearPresetHoverPreview();
            const int revBeforeDrag = m_status.value(QStringLiteral("revision")).toInt();
            const bool spinEnabled = m_colorLift[0] && m_colorLift[0]->isEnabled();
            if (spinEnabled) {
                m_colorLift[0]->setValue(0.05);
            }
            const bool debounced = spinEnabled && inspectorDebounceActive()
                && m_status.value(QStringLiteral("revision")).toInt() == revBeforeDrag;
            const int liveBefore = livePreviewCount();
            const bool liveRendered = renderLiveInspectorPreview();
            const bool liveOk = liveRendered && livePreviewCount() == liveBefore + 1
                && m_status.value(QStringLiteral("revision")).toInt() == revBeforeDrag;
            const bool flushed = flushInspectorDebounce();
            const QJsonObject clip = findClip(QStringLiteral("v2"), QStringLiteral("qe-src"));
            const QJsonObject grade = colorGradeOfClip(clip);
            const bool commitOk = flushed && !inspectorDebounceActive()
                && m_status.value(QStringLiteral("revision")).toInt() == revBeforeDrag + 1
                && tripleIs(grade.value(QStringLiteral("lift")), 0.05, 0.0, 0.0)
                && tripleIs(grade.value(QStringLiteral("gamma")), 1.0, 1.0, 1.0)
                && tripleIs(grade.value(QStringLiteral("gain")), 1.0, 1.0, 1.0)
                && m_colorLiftSlider[0] && nearly(m_colorLiftSlider[0]->doubleValue(), 0.05);
            liveDragDebounceOk = setupClips && spinEnabled && debounced && liveOk && commitOk;
        }

        // Clip tab sections collapse per clip type (video vs audio) and remember it.
        {
            const QStringList sectionKeys{
                QStringLiteral("inspector/clipSection/video/speed"),
                QStringLiteral("inspector/clipSection/video/ramp"),
                QStringLiteral("inspector/clipSection/audio/speed"),
                QStringLiteral("inspector/clipSection/audio/ramp"),
            };
            QHash<QString, bool> sectionHad;
            QHash<QString, QVariant> sectionOld;
            {
                QSettings settings;
                for (const QString &key : sectionKeys) {
                    sectionHad.insert(key, settings.contains(key));
                    sectionOld.insert(key, settings.value(key));
                    settings.remove(key);
                }
                settings.sync();
            }
            const auto hasSectionKey = [](const QString &key) {
                QSettings settings;
                return settings.contains(key);
            };
            const auto sectionKeyValue = [](const QString &key) {
                QSettings settings;
                return settings.value(key).toBool();
            };
            onClipSelected(QStringLiteral("v2"), QStringLiteral("qe-src"));
            bool ok = clipSectionCollapsed(QStringLiteral("speed"))
                && clipSectionCollapsed(QStringLiteral("ramp"))
                && m_clipSpeedToggle && !m_clipSpeedToggle->isChecked()
                && m_clipSpeedToggle->arrowType() == Qt::RightArrow
                && m_clipRampToggle && !m_clipRampToggle->isChecked()
                && m_clipRampToggle->arrowType() == Qt::RightArrow
                && m_clipSpeedSection && m_clipSpeedSection->isHidden()
                && m_clipRampSection && m_clipRampSection->isHidden();
            setClipSectionCollapsed(QStringLiteral("speed"), false);
            ok = ok && !clipSectionCollapsed(QStringLiteral("speed"))
                && clipSectionCollapsed(QStringLiteral("ramp"))
                && m_clipSpeedToggle->isChecked() && m_clipSpeedToggle->arrowType() == Qt::DownArrow
                && !m_clipSpeedSection->isHidden() && m_clipRampSection->isHidden()
                && hasSectionKey(sectionKeys.at(0)) && !sectionKeyValue(sectionKeys.at(0));
            onClipSelected(QStringLiteral("a2"), QStringLiteral("c2"));
            ok = ok && clipSectionCollapsed(QStringLiteral("speed"))
                && clipSectionCollapsed(QStringLiteral("ramp"))
                && !m_clipSpeedToggle->isChecked()
                && m_clipSpeedToggle->arrowType() == Qt::RightArrow
                && m_clipSpeedSection->isHidden()
                && !hasSectionKey(sectionKeys.at(2));
            setClipSectionCollapsed(QStringLiteral("speed"), false);
            ok = ok && !clipSectionCollapsed(QStringLiteral("speed"))
                && m_clipSpeedToggle->isChecked() && m_clipSpeedToggle->arrowType() == Qt::DownArrow
                && !m_clipSpeedSection->isHidden()
                && hasSectionKey(sectionKeys.at(2)) && !sectionKeyValue(sectionKeys.at(2))
                && hasSectionKey(sectionKeys.at(0)) && !sectionKeyValue(sectionKeys.at(0));
            setClipSectionCollapsed(QStringLiteral("speed"), true);
            ok = ok && clipSectionCollapsed(QStringLiteral("speed"))
                && !m_clipSpeedToggle->isChecked()
                && m_clipSpeedToggle->arrowType() == Qt::RightArrow
                && m_clipSpeedSection->isHidden()
                && hasSectionKey(sectionKeys.at(2)) && sectionKeyValue(sectionKeys.at(2))
                && hasSectionKey(sectionKeys.at(0)) && !sectionKeyValue(sectionKeys.at(0));
            {
                QSettings settings;
                for (const QString &key : sectionKeys) {
                    if (sectionHad.value(key)) {
                        settings.setValue(key, sectionOld.value(key));
                    } else {
                        settings.remove(key);
                    }
                }
                settings.sync();
            }
            onClipSelected(QStringLiteral("v2"), QStringLiteral("qe-src"));
            clipSectionCollapseOk = setupClips && ok;
        }

        // Reopening the session keeps the Inspector edits and keyframes.
        {
            const QString sessionDir = m_session.sessionDir();
            QString reopenError;
            const bool reopened = openSession(sessionDir, &reopenError);
            bool ok = reopened && m_session.sessionDir() == sessionDir;
            if (ok) {
                const QJsonObject clip = findClip(QStringLiteral("v2"), QStringLiteral("qe-src"));
                const QJsonObject dst = findClip(QStringLiteral("v2"), QStringLiteral("qe-dst"));
                const QJsonObject grade = colorGradeOfClip(clip);
                bool brightnessOk = false;
                for (const QJsonValue &value : clip.value(QStringLiteral("effects")).toArray()) {
                    const QJsonObject fx = value.toObject();
                    if (fx.value(QStringLiteral("service")).toString() == QStringLiteral("brightness")
                        && fx.value(QStringLiteral("keyframe_param")).toString() == QStringLiteral("level")
                        && fx.value(QStringLiteral("keyframes")).toArray().size() == 2) {
                        brightnessOk = true;
                    }
                }
                ok = ok && !clip.isEmpty() && !dst.isEmpty()
                    && tripleIs(grade.value(QStringLiteral("lift")), 0.05, 0.0, 0.0)
                    && tripleIs(grade.value(QStringLiteral("gamma")), 1.0, 1.0, 1.0)
                    && tripleIs(grade.value(QStringLiteral("gain")), 1.0, 1.0, 1.0)
                    && motionIs(motionOfClip(clip), 1.0, 0.5, 0.5)
                    && nearly(clip.value(QStringLiteral("speed")).toDouble(1.0), 1.0)
                    && brightnessOk
                    && colorGradeOfClip(dst) == gradeIn
                    && motionIs(motionOfClip(dst), 1.5, 0.4, 0.6)
                    && nearly(dst.value(QStringLiteral("speed")).toDouble(1.0), 1.0);
            }
            inspectorReopenOk = setupClips && ok;
            // Leave the original session open, as it was before this block, and
            // write a fresh autosave as the smoke exit does not close the window.
            QString originalError;
            const bool originalReopened = openSession(snapSessionDir, &originalError);
            if (originalReopened) {
                autosaveNow();
                m_autosaveTimer.stop();
            }
            Q_UNUSED(originalError);
        }
    }

    // QoL batch H: empty Library, Inspector and timeline states carry direct
    // actions, the viewers offer an empty-state action, and drop results are
    // announced through QAccessible.
    bool emptyActionsOk = false;
    bool timelineEmptyActionOk = false;
    bool viewerEmptyActionOk = false;
    bool announceOk = false;
    {
        auto *libraryImport = m_libraryEmptyPage
            ? m_libraryEmptyPage->findChild<QPushButton *>(QStringLiteral("libraryEmptyImport"))
            : nullptr;
        auto *effectsAdd = m_effectsEmpty
            ? m_effectsEmpty->findChild<QPushButton *>(QStringLiteral("effectsEmptyAdd"))
            : nullptr;
        auto *transitionsAdd = m_transitionsEmpty
            ? m_transitionsEmpty->findChild<QPushButton *>(QStringLiteral("transitionsEmptyAdd"))
            : nullptr;
        auto *queueRender = m_queueEmpty
            ? m_queueEmpty->findChild<QPushButton *>(QStringLiteral("queueEmptyRender"))
            : nullptr;
        emptyActionsOk = m_libraryStack && m_libraryStack->count() == 2
            && m_libraryStack->currentIndex() == (m_bin->count() > 0 ? 0 : 1)
            && m_libraryEmptyPage && m_libraryEmptyPage->objectName() == QStringLiteral("libraryEmpty")
            && libraryImport && libraryImport->text() == QStringLiteral("Import Media")
            && effectsAdd && effectsAdd->text() == QStringLiteral("Add Effect")
            && transitionsAdd && transitionsAdd->text() == QStringLiteral("Add Transition")
            && queueRender && queueRender->text() == QStringLiteral("New Render")
            && m_effectsEmpty->isVisibleTo(m_effectsEmpty->parentWidget())
                   == (m_effectsList->count() == 0)
            && m_transitionsEmpty->isVisibleTo(m_transitionsEmpty->parentWidget())
                   == (m_transitionsList->count() == 0)
            && m_queueEmpty->isVisibleTo(m_queueEmpty->parentWidget())
                   == (m_queueList->count() == 0);
        // The Library switches to its empty page while the bin has no items.
        {
            const QString savedLibrarySelection = selectedSourceId();
            QSignalBlocker blocker(m_bin);
            m_bin->clear();
            updateLibraryEmptyState();
            const bool switchedToEmpty = m_libraryStack->currentIndex() == 1
                && m_libraryEmptyPage->isVisibleTo(m_libraryStack);
            refreshBin(savedLibrarySelection);
            emptyActionsOk = emptyActionsOk && switchedToEmpty && m_bin->count() > 0
                && m_libraryStack->currentIndex() == 0;
        }

        // Timeline empty states: no tracks offers Open Project, tracks without
        // clips offer Import Media, and clicking the button emits the signal.
        TimelineWidget emptyProbe;
        emptyProbe.resize(640, 320);
        bool openProjectClicked = false;
        bool importMediaClicked = false;
        connect(&emptyProbe, &TimelineWidget::emptyActionRequested, &emptyProbe, [&] {
            if (emptyProbe.emptyActionText() == QStringLiteral("Open Project")) {
                openProjectClicked = true;
            } else if (emptyProbe.emptyActionText() == QStringLiteral("Import Media")) {
                importMediaClicked = true;
            }
        });
        emptyProbe.setTimeline(QJsonObject());
        const bool noTracksState = emptyProbe.emptyActionText() == QStringLiteral("Open Project")
            && emptyProbe.emptyActionRect().isValid();
        const QRect openRect = emptyProbe.emptyActionRect();
        QMouseEvent openClick(QEvent::MouseButtonPress, QPointF(openRect.center()),
                              QPointF(openRect.center()), Qt::LeftButton, Qt::LeftButton,
                              Qt::NoModifier);
        QCoreApplication::sendEvent(&emptyProbe, &openClick);
        emptyProbe.setTimeline(QJsonObject{
            {QStringLiteral("duration_frames"), 100},
            {QStringLiteral("tracks"), QJsonArray{QJsonObject{
                {QStringLiteral("id"), QStringLiteral("v1")},
                {QStringLiteral("name"), QStringLiteral("V1")},
                {QStringLiteral("kind"), QStringLiteral("video")},
                {QStringLiteral("clips"), QJsonArray()},
            }}}});
        const bool noClipsState = emptyProbe.emptyActionText() == QStringLiteral("Import Media")
            && emptyProbe.emptyActionRect().isValid();
        const QRect importRect = emptyProbe.emptyActionRect();
        QMouseEvent importClick(QEvent::MouseButtonPress, QPointF(importRect.center()),
                                QPointF(importRect.center()), Qt::LeftButton, Qt::LeftButton,
                                Qt::NoModifier);
        QCoreApplication::sendEvent(&emptyProbe, &importClick);
        emptyProbe.setTimeline(QJsonObject{
            {QStringLiteral("duration_frames"), 100},
            {QStringLiteral("tracks"), QJsonArray{QJsonObject{
                {QStringLiteral("id"), QStringLiteral("v1")},
                {QStringLiteral("name"), QStringLiteral("V1")},
                {QStringLiteral("kind"), QStringLiteral("video")},
                {QStringLiteral("clips"), QJsonArray{QJsonObject{
                    {QStringLiteral("id"), QStringLiteral("c1")},
                    {QStringLiteral("source_id"), QStringLiteral("s1")},
                    {QStringLiteral("start"), 0},
                    {QStringLiteral("duration"), 25},
                    {QStringLiteral("source_in"), 0},
                }}},
            }}}});
        const bool clipsState = emptyProbe.emptyActionText().isEmpty()
            && !emptyProbe.emptyActionRect().isValid();
        timelineEmptyActionOk = noTracksState && noClipsState && clipsState
            && openProjectClicked && importMediaClicked && m_timeline
            && m_timeline->totalClipCount() > 0 && m_timeline->emptyActionText().isEmpty();

        // Viewer empty states: source viewer without a selected clip offers
        // Import Media; an empty project timeline says to import media.
        const int savedSourceRow = m_bin->currentRow();
        {
            QSignalBlocker blocker(m_bin);
            m_bin->setCurrentRow(-1);
        }
        refreshSourceViewer();
        const bool sourceEmptyOk = m_sourcePreview
            && m_sourcePreview->emptyAction() == QStringLiteral("Import Media");
        {
            QSignalBlocker blocker(m_bin);
            m_bin->setCurrentRow(
                savedSourceRow >= 0 ? savedSourceRow : (m_bin->count() > 0 ? 0 : -1));
        }
        refreshSourceViewer();
        const bool sourceBackOk = m_sourcePreview && m_sourcePreview->emptyAction().isEmpty();

        const QJsonObject savedStatus = m_status;
        QJsonObject emptyStatus = savedStatus;
        QJsonArray emptyTracks = emptyStatus.value(QStringLiteral("tracks")).toArray();
        for (int i = 0; i < emptyTracks.size(); ++i) {
            QJsonObject track = emptyTracks.at(i).toObject();
            track.insert(QStringLiteral("clips"), QJsonArray());
            emptyTracks[i] = track;
        }
        emptyStatus.insert(QStringLiteral("tracks"), emptyTracks);
        m_status = emptyStatus;
        loadPreview(0);
        const bool projectEmptyOk = m_preview
            && m_preview->emptyAction() == QStringLiteral("Import Media");
        m_status = savedStatus;
        loadPreview(m_playhead);
        const bool viewerBackOk = m_preview && m_preview->emptyAction().isEmpty();
        viewerEmptyActionOk = sourceEmptyOk && sourceBackOk && projectEmptyOk && viewerBackOk;

        // A failed timeline drop announces the result to assistive technology.
        const int before = m_announcementCount;
        const QString missingFile = QDir(m_session.sessionDir())
            .filePath(QStringLiteral("smoke-missing-drop.mp4"));
        onTimelineFilesDropped(QStringList{missingFile}, 0, QStringLiteral("v1"));
        announceOk = m_announcementCount == before + 1
            && m_lastAnnouncement.contains(QStringLiteral("Drop failed"))
            && statusBar()->currentMessage().contains(QStringLiteral("Drop failed"));
    }

    out << "SMOKE_OK"
        << " selection=" << initialSelection
        << " before_rev=" << beforeRevision
        << " after_split_rev=" << afterSplitRevision
        << " split_clip=" << splitSelection
        << " after_undo_rev=" << afterUndoRevision
        << " v1_clips=" << v1ClipsAfterUndo
        << " after_move_rev=" << afterMoveRevision
        << " moved_track=" << movedTrack
        << " moved_duration=" << movedDuration
        << " after_trim_rev=" << afterTrimRevision
        << " trimmed_duration=" << trimmedDuration
        << " after_drag_undo_rev=" << afterDragUndoRevision
        << " v1_clips_final=" << v1ClipsFinal
        << " restored_duration=" << restoredDuration
        << " drag_slop_ok=" << (dragSlopOk ? 1 : 0)
        << " ruler_scrub_ok=" << (rulerScrubOk ? 1 : 0)
        << " box_split_ok=" << (boxSplitOk ? 1 : 0)
        << " single_click_ok=" << (singleClickOk ? 1 : 0)
        << " ctrl_add_ok=" << (ctrlAddOk ? 1 : 0)
        << " ctrl_remove_ok=" << (ctrlRemoveOk ? 1 : 0)
        << " shift_range_ok=" << (shiftRangeOk ? 1 : 0)
        << " empty_click_ok=" << (emptyClickOk ? 1 : 0)
        << " box_select_ok=" << (boxSelectOk ? 1 : 0)
        << " box_left_only_ok=" << (boxLeftOnlyOk ? 1 : 0)
        << " box_add_ok=" << (boxAddOk ? 1 : 0)
        << " group_move_ok=" << (groupMoveOk ? 1 : 0)
        << " group_move_undo_ok=" << (groupMoveUndoOk ? 1 : 0)
        << " reselect_ok=" << (reselectOk ? 1 : 0)
        << " batch_lift_ok=" << (batchLiftOk ? 1 : 0)
        << " batch_lift_undo_ok=" << (batchLiftUndoOk ? 1 : 0)
        << " batch_extract_ok=" << (batchExtractOk ? 1 : 0)
        << " batch_extract_undo_ok=" << (batchExtractUndoOk ? 1 : 0)
        << " batch_dup_ok=" << (batchDupOk ? 1 : 0)
        << " batch_dup_undo_ok=" << (batchDupUndoOk ? 1 : 0)
        << " box_cleanup_ok=" << (boxCleanupOk ? 1 : 0)
        << " track_click_ok=" << (trackClickOk ? 1 : 0)
        << " track_reorder_ok=" << (trackReorderOk ? 1 : 0)
        << " track_reorder_undo_ok=" << (trackReorderUndoOk ? 1 : 0)
        << " track_audio_reorder_ok=" << (trackAudioReorderOk ? 1 : 0)
        << " track_audio_reorder_undo_ok=" << (trackAudioReorderUndoOk ? 1 : 0)
        << " track_clamp_ok=" << (trackClampOk ? 1 : 0)
        << " track_reorder_cleanup_ok=" << (trackReorderCleanupOk ? 1 : 0)
        << " markers_before=" << 0
        << " after_marker_rev=" << afterMarkerRev
        << " markers_after_add=" << markersAfterAdd
        << " marker_id=" << markerId
        << " marker_frame=" << markerFrame
        << " marker_category=" << markerCategory
        << " marker_color=" << markerColor
        << " after_marker_remove_rev=" << afterMarkerRemoveRev
        << " markers_after_remove=" << markersAfterRemove
        << " pending_before_approve=" << pendingBeforeApprove
        << " approval_id=" << approvalId
        << " pending_after_approve=" << pendingAfterApprove
        << " approved_v1_clips=" << v1ClipsAfterApprove
        << " ai_clip_present=" << (aiClipPresent ? 1 : 0)
        << " v1_clips_after_approve_undo=" << v1ClipsAfterApproveUndo
        << " mode_initial=" << modeInitial
        << " mode_co_edit=" << modeCoEdit
        << " mode_suggest=" << modeSuggest
        << " snap_points=" << snapPoints
        << " zoom_ok=" << (zoomed && fit ? 1 : 0)
        << " snap_start=" << snapStart
        << " snap_after_undo=" << snapAfterUndoStart
        << " a1_muted=" << (a1Muted ? 1 : 0)
        << " a1_muted_after_undo=" << (a1MutedAfterUndo ? 1 : 0)
        << " zone_start=" << zoneStart
        << " zone_frames=" << zoneFrames
        << " zone_range_start=" << zoneRangeStart
        << " zone_range_frames=" << zoneRangeFrames
        << " zone_cleared=" << (zoneCleared ? 1 : 0)
        << " bin_source=" << binSource
        << " overwrite_clips=" << overwriteClips
        << " overwrite_duration=" << overwriteDuration
        << " insert_clips=" << insertClips
        << " insert_shift=" << insertShift
        << " ripple_duration=" << rippleDuration
        << " ripple_shift=" << rippleShift
        << " v2_clips_after_undo=" << v2ClipsAfterUndo
        << " dialog_ok=" << (dialogOk ? 1 : 0)
        << " effect_count=" << effectCount
        << " effect_service=" << effectService
        << " effect_id=" << effectId
        << " effect_level=" << QString::number(effectLevel, 'g', 6)
        << " effect_disabled=" << (effectDisabled ? 1 : 0)
        << " effect_level_edit=" << QString::number(effectLevelEdit, 'g', 6)
        << " kf_dialog=" << (kfDialogCombinedOk ? 1 : 0)
        << " kf_effect_param=" << kfEffectParam
        << " kf_effect_count=" << kfEffectCount
        << " kf_effect_interp=" << kfEffectInterp
        << " tr_dialog=" << (trDialogCombinedOk ? 1 : 0)
        << " tr_added=" << (trAddOk ? 1 : 0)
        << " tr_add_service=" << trAddService
        << " tr_add_from=" << trAddFrom
        << " tr_add_to=" << trAddTo
        << " tr_updated=" << (trUpdateOk ? 1 : 0)
        << " tr_update_service=" << trUpdateService
        << " tr_update_from=" << (trUpdateFrom.isEmpty() ? QStringLiteral("background") : trUpdateFrom)
        << " tr_update_disabled=" << (trUpdateDisabled ? 1 : 0)
        << " tr_removed=" << ((trRemoved && trAfterRemoveCount == 0) ? 1 : 0)
        << " tr_undo_update=" << (trUndoUpdateOk ? 1 : 0)
        << " tr_undo_add=" << (trUndoAddOk ? 1 : 0)
        << " tr_undo_remove=" << (trUndoRemoveOk ? 1 : 0)
        << " tr_all_ok=" << (trAllOk ? 1 : 0)
        << " mix_set=" << (mixSet ? 1 : 0)
        << " mix_gain=" << mixAfterSet.value(QStringLiteral("gain_db")).toDouble()
        << " mix_pan=" << mixAfterSet.value(QStringLiteral("pan")).toDouble()
        << " mix_widgets=" << (mixWidgetsOk ? 1 : 0)
        << " mix_reject=" << (mixReject ? 1 : 0)
        << " mix_muted=" << ((mixMuteSet && mixMuted && mixMutedWidget) ? 1 : 0)
        << " mix_undo_mute=" << (mixSetKept ? 1 : 0)
        << " mix_undo_set=" << (mixCleared ? 1 : 0)
        << " mix_all_ok=" << (mixAllOk ? 1 : 0)
        << " speed_clip=" << speedClipId
        << " speed_set=" << (speedSetOk ? 1 : 0)
        << " speed_duration=" << speedClipAfter.value(QStringLiteral("duration")).toInt()
        << " speed_widget=" << (speedWidgetOk ? 1 : 0)
        << " speed_reject=" << (speedRejectOk ? 1 : 0)
        << " speed_undo=" << (speedUndoOk ? 1 : 0)
        << " speed_redo=" << (speedRedoOk ? 1 : 0)
        << " speed_all_ok=" << (speedAllOk ? 1 : 0)
        << " ramp_set=" << (rampSet ? 1 : 0)
        << " ramp_widget=" << (rampWidgetOk ? 1 : 0)
        << " ramp_reject=" << (rampReject ? 1 : 0)
        << " ramp_undo=" << (rampUndoOk ? 1 : 0)
        << " ramp_all_ok=" << (rampAllOk ? 1 : 0)
        << " jl_track=" << jlTrackId
        << " jl_out=" << jlOutId
        << " jl_dialog=" << (jlDialogOk ? 1 : 0)
        << " jl_jcut=" << (jlJOk ? 1 : 0)
        << " jl_reject=" << (jlRejectOk ? 1 : 0)
        << " jl_undo=" << (jlUndoOk ? 1 : 0)
        << " jl_redo=" << (jlRedoOk ? 1 : 0)
        << " jl_lcut=" << (jlLOk ? 1 : 0)
        << " jl_restore=" << (jlRestoreOk ? 1 : 0)
        << " jl_all_ok=" << (jlAllOk ? 1 : 0)
        << " scopes_width=" << scopesWidth
        << " scopes_height=" << scopesHeight
        << " scopes_pixels=" << scopesPixels
        << " scopes_mean_luma=" << scopesMeanLuma
        << " scopes_luma_bins=" << scopesLumaBins
        << " scopes_ok=" << (scopesOk ? 1 : 0)
        << " grade_effects=" << gradeEffects
        << " grade_gain_r=" << QString::number(gradeGainR, 'g', 6)
        << " grade_ok=" << (gradeOk ? 1 : 0)
        << " lut_effects=" << lutEffects
        << " lut_ok=" << (lutOk ? 1 : 0)
        << " motion_effects=" << motionEffects
        << " motion_ok=" << (motionOk ? 1 : 0)
        << " style_grades=" << styleGrades
        << " style_motions=" << styleMotions
        << " style_ok=" << (styleOk ? 1 : 0)
        << " recut_shots=" << recutShots
        << " recut_grades=" << recutGrades
        << " recut_motions=" << recutMotions
        << " recut_ok=" << (recutOk ? 1 : 0)
        << " kf_graph_points=" << kfGraphPoints
        << " kf_graph_ok=" << (kfGraphOk ? 1 : 0)
        << " edl_events=" << edlEvents
        << " edl_ok=" << (edlOk ? 1 : 0)
        << " fcpxml_clips=" << fcpxmlClips
        << " fcpxml_assets=" << fcpxmlAssets
        << " fcpxml_ok=" << (fcpxmlOk ? 1 : 0)
        << " edl_import_events=" << edlImportEvents
        << " edl_import_skipped=" << edlImportSkipped
        << " edl_import_ok=" << (edlImportOk ? 1 : 0)
        << " fcpxml_import_clips=" << fcpxmlImportClips
        << " fcpxml_import_skipped=" << fcpxmlImportSkipped
        << " fcpxml_import_ok=" << (fcpxmlImportOk ? 1 : 0)
        << " markers_after_edit=" << markersAfterEdit
        << " edited_text=" << editedText
        << " edited_category=" << editedCategory
        << " edited_duration=" << editedDuration
        << " edited_color=" << editedColor
        << " import_id=" << importId
        << " import_length=" << importLength
        << " waveform_peaks=" << waveformPeaks
        << " waveform_clips=" << waveformClips
        << " waveform_clips_after_undo=" << waveformClipsAfterUndo
        << " effects_after_remove=" << effectsAfterRemove
        << " history_rows=" << historyRows
        << " journal_entries=" << journalEntries
        << " history_synced=" << (historySynced ? 1 : 0)
        << " autosave_written=" << (autosaveFirst ? 1 : 0)
        << " autosave_rewritten=" << (autosaveSecond ? 1 : 0)
        << " autosave_revision=" << autosaveRevision
        << " autosave_file=" << (autosaveFile ? 1 : 0)
        << " autosave_meta=" << (autosaveMeta ? 1 : 0)
        << " recovered_on_open=" << (recoveredOnOpen ? 1 : 0)
        << " recovery_clean=" << (recoveryClean ? 1 : 0)
        << " recovery_text_ok=" << (recoveryTextOk ? 1 : 0)
        << " recovery_dialog_text=" << (recoveryDialogText ? 1 : 0)
        << " recovery_dialog_readonly=" << (recoveryDialogReadOnly ? 1 : 0)
        << " recovery_archive=" << recoveredArchive
        << " recovery_archive_listed=" << (recoveryArchiveListed ? 1 : 0)
        << " recovery_archive_reopened=" << (recoveryArchiveReopened ? 1 : 0)
        << " archive_created=" << (archiveCreated ? 1 : 0)
        << " archive_restored=" << (archiveRestored ? 1 : 0)
        << " archive_portable_media=" << (archivePortableMedia ? 1 : 0)
        << " archive_editable=" << (archiveEditable ? 1 : 0)
        << " redesign_ok=" << (redesignOk ? 1 : 0)
        << " settings_categories=" << (settingsCategoriesOk ? 1 : 0)
        << " modal_scrim=" << (modalScrimOk ? 1 : 0)
        << " dialog_chrome=" << (dialogChromeOk ? 1 : 0)
        << " a11y_ok=" << (a11yOk ? 1 : 0)
        << " title_lights_ok=" << (titleLightsOk ? 1 : 0)
        << " timeline_a11y_ok=" << (timelineA11yOk ? 1 : 0)
        << " editor_focus_ok=" << (editorFocusOk ? 1 : 0)
        << " mnemonics_ok=" << (mnemonicsOk ? 1 : 0)
        << " zone_shortcut_ok=" << (zoneShortcutOk ? 1 : 0)
        << " nudge_ok=" << (nudgeOk ? 1 : 0)
        << " contrast_light_ok=" << (lightContrastOk ? 1 : 0)
        << " contrast_dark_ok=" << (darkContrastOk ? 1 : 0)
        << " file_submenus_ok=" << (fileSubmenusOk ? 1 : 0)
        << " dirty_state_ok=" << (dirtyStateOk ? 1 : 0)
        << " single_viewer_ok=" << (singleViewerOk ? 1 : 0)
        << " theme_light=" << (lightApplied ? 1 : 0)
        << " theme_back=" << (themeBack ? 1 : 0)
        << " ui_font=" << QString(Theme::uiFontFamily()).replace(QLatin1Char(' '), QLatin1Char('_'))
        << " mono_font=" << QString(Theme::monoFontFamily()).replace(QLatin1Char(' '), QLatin1Char('_'))
        << " ui_font_ok="
        << (QApplication::font().family() == Theme::uiFontFamily()
                && QApplication::font().pixelSize() == 13 ? 1 : 0)
        << " min_hint=" << minimumSizeHint().width() << "x" << minimumSizeHint().height()
        << " fit_small=" << fittedWindowSize(QSize(1440, 900), QSize(1280, 672)).width() << "x"
        << fittedWindowSize(QSize(1440, 900), QSize(1280, 672)).height()
        << " fit_large=" << fittedWindowSize(QSize(1440, 900), QSize(2560, 1400)).width() << "x"
        << fittedWindowSize(QSize(1440, 900), QSize(2560, 1400)).height()
        << " window_fit="
        << (fittedWindowSize(QSize(1440, 900), QSize(1280, 672)) == QSize(1280, 672)
                && fittedWindowSize(QSize(1440, 900), QSize(2560, 1400)) == QSize(1440, 900)
                && fittedWindowSize(QSize(1440, 900), QSize(1024, 600)) == QSize(1024, 600)
                && minimumSizeHint().width() <= 1280 && minimumSizeHint().height() <= 672
            ? 1 : 0)
        << " tc_valid=" << (tcValid ? 1 : 0)
        << " tc_frame=" << tcFrame
        << " tc_bare=" << (tcBare ? 1 : 0)
        << " tc_bare_frame=" << tcBareFrame
        << " tc_invalid_rejected=" << (tcInvalid ? 1 : 0)
        << " palette_all=" << paletteAll
        << " palette_render=" << (paletteRender ? 1 : 0)
        << " palette_theme=" << (paletteTheme ? 1 : 0)
        << " palette_empty=" << paletteEmpty
        << " shortcut_rebind=" << (shortcutRebind ? 1 : 0)
        << " shortcut_applied=" << (shortcutApplied ? 1 : 0)
        << " shortcut_restored=" << (shortcutRestored ? 1 : 0)
        << " profile_applied=" << (profileApplied ? 1 : 0)
        << " profile_w=" << profileW
        << " profile_h=" << profileH
        << " profile_fps=" << profileNum << "/" << profileDen
        << " profile_aspect=" << appliedAspectNum << ":" << appliedAspectDen
        << " profile_rev=" << profileRev
        << " profile_undone=" << (profileUndone ? 1 : 0)
        << " marker_drag_frame=" << markerDragFrame
        << " marker_drag_rev=" << markerDragRevision
        << " marker_drag_undone_frame=" << markerDragUndoneFrame
        << " snapshot_created=" << (snapshotCreated ? 1 : 0)
        << " snapshot_id=" << snapshotId
        << " snapshot_listed=" << (snapshotListed ? 1 : 0)
        << " snapshot_restored=" << (snapshotRestored ? 1 : 0)
        << " title_dialog_ok=" << (titleDialogOk ? 1 : 0)
        << " title_dialog_rejects=" << (titleDialogRejects ? 1 : 0)
        << " title_added=" << (titleAddOk ? 1 : 0)
        // Text is printed percent-encoded (UTF-8) so the SMOKE_OK line stays
        // ASCII on every console code page while still proving Unicode content.
        << " title_text_add=" << QString::fromLatin1(titleAfterAdd.value(QStringLiteral("text")).toString().toUtf8().toPercentEncoding())
        << " title_edit=" << (titleEditOk ? 1 : 0)
        << " title_text_edit=" << QString::fromLatin1(titleAfterEdit.value(QStringLiteral("text")).toString().toUtf8().toPercentEncoding())
        << " title_size_edit=" << titleAfterEdit.value(QStringLiteral("font_size")).toInt()
        << " title_color_edit=" << titleAfterEdit.value(QStringLiteral("color")).toString()
        << " title_undo=" << (titleUndoOk ? 1 : 0)
        << " title_redo=" << (titleRedoOk ? 1 : 0)
        << " title_locked_track=" << (titleLocked ? 1 : 0)
        << " title_locked_edit_refused=" << (titleLockedEditRefused ? 1 : 0)
        << " title_locked_add_refused=" << (titleLockedAddRefused ? 1 : 0)
        << " title_locked_intact=" << (titleLockedIntact ? 1 : 0)
        << " title_reopened=" << (titleReopenedOk ? 1 : 0)
        << " proxy_candidate=" << (blueCandidateBefore ? 1 : 0)
        << " proxy_generator_excluded=" << (generatorExcluded ? 1 : 0)
        << " proxy_missing_before=" << proxyMissingBefore
        << " proxies_built=" << proxiesBuilt
        << " proxy_ready_after=" << proxyReadyAfter
        << " proxy_missing_after=" << proxyMissingAfter
        << " proxies_built_again=" << proxiesBuiltAgain
        << " proxy_blue_state=" << blueProxyState
        << " proxy_blue_file=" << (blueProxyFile ? 1 : 0)
        << " proxy_stale_detected=" << (staleDetected ? 1 : 0)
        << " proxy_stale_chip=" << (staleChip ? 1 : 0)
        << " proxy_stale_rebuilt=" << (staleRebuilt ? 1 : 0)
        << " proxy_delete_ok=" << ((proxyDeleted && proxyDeleteOriginalKept) ? 1 : 0)
        << " proxy_delete_file_gone="
        << ((proxyDeleteFileGone && proxyDeleteCandidateAgain) ? 1 : 0)
        << " proxy_rebuilt_after_delete=" << (proxyRebuiltAfterDelete ? 1 : 0)
        << " proxies_toggled_off=" << (proxiesToggledOff ? 1 : 0)
        << " proxies_toggled_on=" << (proxiesToggledOn ? 1 : 0)
        << " presets_count=" << presetArray.size()
        << " preset_draft=" << (presetDraft ? 1 : 0)
        << " preset_png=" << (presetPng ? 1 : 0)
        << " dialog_sequence=" << (dialogSequence ? 1 : 0)
        << " dialog_sequence_rejects_plain=" << (dialogSequenceRejectsPlain ? 1 : 0)
        << " dialog_preset=" << (dialogPreset ? 1 : 0)
        << " queue_job_id=" << firstJobId
        << " enqueue_status=" << (enqueueStatus ? 1 : 0)
        << " queued_before_run=" << queuedBeforeRun
        << " queue_list_before_run=" << queueListBeforeRun
        << " queue_worker_ok=" << (workerOk ? 1 : 0)
        << " queue_completed=" << completedAfterRun
        << " queue_failed=" << failedAfterRun
        << " queue_job_outputs=" << firstJobOutputs
        << " queue_job_revision=" << firstJobRevision
        << " queue_revision_ok=" << (queueRevisionOk ? 1 : 0)
        << " queue_snapshot_ok=" << (queueSnapshotWritten ? 1 : 0)
        << " queue_list_revision=" << (queueListRevision ? 1 : 0)
        << " sequence_files=" << sequenceFiles
        << " sequence_starts_at_one=" << (sequenceStartsAtOne ? 1 : 0)
        << " cancel_selected=" << (cancelSelected ? 1 : 0)
        << " queue_cancelled=" << (cancelledOnce ? 1 : 0)
        << " queue_status_ok=" << (queueStatusOk ? 1 : 0)
        << " async_still_return_ms=" << asyncStillReturnMs
        << " async_still_wait_ms=" << asyncStillWaitMs
        << " async_still_ok=" << (asyncStillOk ? 1 : 0)
        << " async_source_return_ms=" << asyncSourceReturnMs
        << " async_source_wait_ms=" << asyncSourceWaitMs
        << " async_source_ok=" << (asyncSourceOk ? 1 : 0)
        << " playback_running=" << (playbackStarted ? 1 : 0)
        << " playback_command=" << (playbackCommand ? 1 : 0)
        << " playback_clip=" << (playbackClipExists ? 1 : 0)
        << " playback_stopped=" << (playbackStopped ? 1 : 0)
        << " viewer_zoom_ok=" << (viewerZoomOk ? 1 : 0)
        << " viewer_overlay_ok=" << (viewerOverlayOk ? 1 : 0)
        << " preview_audio_ok=" << (previewAudioOk ? 1 : 0)
        << " buffering_surface_ok=" << (bufferingSurfaceOk ? 1 : 0)
        << " playback_error_ok=" << (playbackErrorOk ? 1 : 0)
        << " loop_zone_ok=" << (loopZoneOk ? 1 : 0)
        << " source_playback_ok=" << (sourcePlaybackOk ? 1 : 0)
        << " peek_ok=" << (peekOk ? 1 : 0)
        << " meter_buckets=" << meterBuckets
        << " meter_peak=" << QString::number(meterPeakMaxValue, 'f', 3)
        << " meter_live=" << QString::number(meterLivePeak, 'f', 3)
        << " meter_signal=" << (meterSignal ? 1 : 0)
        << " meter_reset=" << (meterReset ? 1 : 0)
        << " source_in=" << sourceInFrame
        << " source_out=" << sourceOutFrame
        << " source_preview_frame=" << sourcePreviewFrame
        << " source_marks_ok=" << (sourceMarksOk ? 1 : 0)
        << " source_insert_ok=" << (sourceInsertOk ? 1 : 0)
        << " source_insert_undone=" << (sourceInsertUndone ? 1 : 0)
        << " library_dialog_ok=" << (libraryDialogOk ? 1 : 0)
        << " library_dialog_rejects=" << (libraryDialogRejects ? 1 : 0)
        << " library_favorite_ok=" << (libraryFavoriteOk ? 1 : 0)
        << " library_keywords_ok=" << (libraryKeywordsOk ? 1 : 0)
        << " library_undo_ok=" << (libraryUndoOk ? 1 : 0)
        << " library_redo_ok=" << (libraryRedoOk ? 1 : 0)
        << " library_search_ok=" << (librarySearchOk ? 1 : 0)
        << " library_filter_ok=" << (libraryFilterOk ? 1 : 0)
        << " library_reopened=" << (libraryReopenedOk ? 1 : 0)
        << " library_sort_ok=" << (librarySortOk ? 1 : 0)
        << " library_date_sort_ok=" << (libraryDateSortOk ? 1 : 0)
        << " library_unused_filter_ok=" << (libraryUnusedFilterOk ? 1 : 0)
        << " library_usage_ok=" << (libraryUsageOk ? 1 : 0)
        << " library_details_ok=" << (libraryDetailsOk ? 1 : 0)
        << " library_multi_favorite_ok=" << (libraryMultiFavoriteOk ? 1 : 0)
        << " library_multi_keywords_ok=" << (libraryMultiKeywordsOk ? 1 : 0)
        << " library_remove_used_ok=" << (libraryRemoveUsedOk ? 1 : 0)
        << " library_reveal_ok=" << (libraryRevealOk ? 1 : 0)
        << " library_timeline_drop_ok=" << (libraryTimelineDropOk ? 1 : 0)
        << " library_viewport_drop_ok=" << (libraryViewportDropOk ? 1 : 0)
        << " layout_roundtrip_ok=" << (layoutRoundtripOk ? 1 : 0)
        << " panel_focus_ok=" << (panelFocusOk ? 1 : 0)
        << " timecode_focus_ok=" << (timecodeFocusOk ? 1 : 0)
        << " relative_timecode_ok=" << (relativeTimecodeOk ? 1 : 0)
        << " undo_label_ok=" << (undoLabelOk ? 1 : 0)
        << " shortcut_overlay_ok=" << (shortcutOverlayOk ? 1 : 0)
        << " palette_recent_ok=" << (paletteRecentOk ? 1 : 0)
        << " import_dir_ok=" << (importDirOk ? 1 : 0)
        << " save_state_ok=" << (saveStateOk ? 1 : 0)
        << " recent_menu_ok=" << (recentMenuOk ? 1 : 0)
        << " dirty_prompt_ok=" << (dirtyPromptOk ? 1 : 0)
        << " quick_snapshot_ok=" << (quickSnapshotOk ? 1 : 0)
        << " editor_drop_ok=" << (editorDropOk ? 1 : 0)
        << " paste_attributes_ok=" << (pasteAttributesOk ? 1 : 0)
        << " reset_param_ok=" << (resetParamOk ? 1 : 0)
        << " preset_hover_ok=" << (presetHoverOk ? 1 : 0)
        << " keyframe_nav_ok=" << (keyframeNavOk ? 1 : 0)
        << " slider_modifiers_ok=" << (sliderModifiersOk ? 1 : 0)
        << " live_drag_debounce_ok=" << (liveDragDebounceOk ? 1 : 0)
        << " clip_section_collapse_ok=" << (clipSectionCollapseOk ? 1 : 0)
        << " inspector_reopen_ok=" << (inspectorReopenOk ? 1 : 0)
        << " save_tooltip_ok=" << (saveTooltipOk ? 1 : 0)
        << " approval_highlight_ok=" << (approvalHighlightOk ? 1 : 0)
        << " approval_jump_ok=" << (approvalJumpOk ? 1 : 0)
        << " approval_jump_once_ok=" << (approvalJumpOnceOk ? 1 : 0)
        << " queue_toast_ok=" << (queueToastOk ? 1 : 0)
        << " title_render_ok=" << (titleRenderOk ? 1 : 0)
        << " queue_dup_ok=" << (queueDupOk ? 1 : 0)
        << " queue_reorder_ok=" << (queueReorderOk ? 1 : 0)
        << " queue_edit_dialog_ok=" << (queueEditDialogOk ? 1 : 0)
        << " queue_update_ok=" << (queueUpdateOk ? 1 : 0)
        << " queue_button_state_ok=" << (queueButtonStateOk ? 1 : 0)
        << " queue_open_reveal_ok=" << (queueOpenRevealOk ? 1 : 0)
        << " queue_copy_path_ok=" << (queueCopyPathOk ? 1 : 0)
        << " render_estimate_ok=" << (renderEstimateOk ? 1 : 0)
        << " render_setting_ok=" << (renderSettingOk ? 1 : 0)
        << " settings_search_ok=" << (settingsSearchOk ? 1 : 0)
        << " settings_reset_ok=" << (settingsResetOk ? 1 : 0)
        << " system_theme_ok=" << (systemThemeOk ? 1 : 0)
        << " compact_density_ok=" << (compactDensityOk ? 1 : 0)
        << " empty_actions_ok=" << (emptyActionsOk ? 1 : 0)
        << " timeline_empty_action_ok=" << (timelineEmptyActionOk ? 1 : 0)
        << " viewer_empty_action_ok=" << (viewerEmptyActionOk ? 1 : 0)
        << " announce_ok=" << (announceOk ? 1 : 0)
        << " screenshot=" << (saved ? screenshotPath : QStringLiteral("FAILED"))
        << "\n";
    QApplication::exit(saved ? 0 : 3);
}


