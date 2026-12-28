#pragma once

#include <QList>
#include <QString>
#include <QStringList>
#include <QUrl>
#include <QWidget>

class QCheckBox;
class QComboBox;
class QDragEnterEvent;
class QDropEvent;
class QFrame;
class QLabel;
class QMenu;
class QPushButton;
class QScrollArea;
class QSpinBox;
class QToolButton;
class QVBoxLayout;

/// One built-in project template offered by the launcher. Mirrors the template
/// IDs understood by `widevideo session new --template` (crates/widevideo-host).
struct LauncherTemplate {
    QString id;
    QString label;
    QString description;
    QString aspectRatio;
    int width = 0;
    int height = 0;
    int fpsNum = 0;
    int fpsDen = 1;
};

/// What the launcher asks the application to open. The launcher never starts a
/// host process itself: main.cpp turns this into a session and only then builds
/// the editor window, so failures stay on the launcher with an inline message.
struct LauncherRequest {
    enum class Kind { None, NewFromTemplate, OpenProject, OpenSession, RestoreArchive };
    Kind kind = Kind::None;
    QString path;
    QString templateId;
    QString templateLabel;
    QString projectName;
    QString baseDir;
    // Explicit profile chosen in the New Project dialog. When width/height and
    // fpsNum are set, prepareSession synthesizes a project template from them
    // instead of using a built-in template id.
    QString aspectRatio;
    int aspectNum = 0;
    int aspectDen = 0;
    int width = 0;
    int height = 0;
    int fpsNum = 0;
    int fpsDen = 1;
};

/// Project profile selected in the launcher's New Project and Settings dialogs.
struct LauncherProfile {
    QString aspectRatio;
    int width = 0;
    int height = 0;
    int fps = 0;
    int fpsDen = 1;
};

/// Linked Aspect ratio, Resolution and Frame rate dropdowns shared by the New
/// Project dialog and the combined Settings dialog. Resolution and Frame rate
/// each offer a Custom... entry that reveals width/height and fps num/den
/// spin boxes for sizes and fractional rates outside the presets.
class ProjectProfileFields {
public:
    ProjectProfileFields(QWidget *parent, const LauncherProfile &seed,
                         const QString &aspectName, const QString &resolutionName,
                         const QString &fpsName);

    QComboBox *aspectField() const;
    QComboBox *resolutionField() const;
    QComboBox *fpsField() const;
    /// Field widgets for form rows: the resolution/fps dropdown with the
    /// custom entry fields underneath (hidden until Custom... is chosen).
    QWidget *resolutionEditor() const;
    QWidget *fpsEditor() const;
    LauncherProfile profile() const;
    /// Reset every field to the given profile, including presets/custom mode.
    void setProfile(const LauncherProfile &profile);

private:
    void populateResolutions(const QString &aspect);
    void updateCustomRows();
    void updateCustomAspect();
    bool resolutionIsCustom() const;
    bool fpsIsCustom() const;

    LauncherProfile m_seed;
    QComboBox *m_aspect = nullptr;
    QComboBox *m_resolution = nullptr;
    QComboBox *m_fps = nullptr;
    QWidget *m_resolutionEditor = nullptr;
    QWidget *m_fpsEditor = nullptr;
    QWidget *m_sizeRow = nullptr;
    QWidget *m_rateRow = nullptr;
    QSpinBox *m_width = nullptr;
    QSpinBox *m_height = nullptr;
    QSpinBox *m_fpsNum = nullptr;
    QSpinBox *m_fpsDen = nullptr;
    QLabel *m_customAspect = nullptr;
    QString m_baseAspect;
};

struct RecentProject {
    QString name;
    QString sessionDir;
    QString kind;
    qint64 lastOpened = 0;
};

/// Start window: New Project, Open Project, Open Session, Restore Archive,
/// recent sessions and launcher preferences. Shell-only; all session creation
/// and opening runs through the same widevideo CLI/host flows as the editor.
class LauncherWindow : public QWidget {
    Q_OBJECT
public:
    explicit LauncherWindow(QWidget *parent = nullptr);

    void setWidevideoPath(const QString &path);
    QString widevideoPath() const { return m_widevideoPath; }
    void setSmokeMode(bool smoke) { m_smokeMode = smoke; }
    bool isSmokeMode() const { return m_smokeMode; }

    const LauncherRequest &pendingRequest() const { return m_request; }

    void showError(const QString &message);
    void clearError();
    void reloadRecents();
    void updateSkipCheckbox();
    /// Accept dropped `.kdenlive` projects, `.widearchive` files and session
    /// folders: fills the pending request and emits openRequested(). Returns
    /// false and shows an inline error when nothing droppable was given.
    bool handleDroppedUrls(const QList<QUrl> &urls);

    /// Scripted `--launcher-smoke` checks plus screenshot; exits the app.
    void runSmoke(const QString &screenshotPath);

protected:
    bool nativeEvent(const QByteArray &eventType, void *message, qintptr *result) override;
    void dragEnterEvent(QDragEnterEvent *event) override;
    void dropEvent(QDropEvent *event) override;

signals:
    void openRequested();
    void settingsChanged();

private:
    void buildUi();
    void refreshRecents();
    void rebuildReopenMenu();
    void chooseNewProject();
    void chooseOpenProject();
    void chooseOpenSession();
    void chooseRestoreArchive();
    void chooseSettings();
    void openRecent(const RecentProject &recent);

    QString m_widevideoPath;
    bool m_smokeMode = false;
    LauncherRequest m_request;

    QLabel *m_errorLabel = nullptr;
    QMenu *m_reopenMenu = nullptr;
    QScrollArea *m_recentsScroll = nullptr;
    QWidget *m_recentsHost = nullptr;
    QVBoxLayout *m_recentsLayout = nullptr;
};

namespace Launcher {

const QList<LauncherTemplate> &templates();
QString sanitizeName(const QString &raw);
QString uniqueDir(const QString &baseDir, const QString &name);
QString appSessionsRoot();

QList<RecentProject> loadRecents();
void saveRecents(const QList<RecentProject> &recents);
void addRecent(const QString &name, const QString &sessionDir, const QString &kind);
void removeRecent(const QString &sessionDir);
bool recentExists(const RecentProject &recent);
bool recentNeedsRecovery(const RecentProject &recent);

QString defaultProjectDir();
QString defaultTemplateId();
/// Template id matching a profile: a built-in template when one matches, or a
/// synthetic `launcher-WxH-FPS` id for custom combinations.
QString templateIdForProfile(const LauncherProfile &profile);
/// Default profile for new projects. A built-in template id resolves to that
/// template; a saved custom profile resolves to its explicit fields.
LauncherProfile defaultProjectProfile(const QString &templateId = QString());
QString savedWidevideoPath();
bool defaultSkipLauncher();
/// "Open Last Project on Launch": start straight into the newest recent
/// session without showing the launcher first.
bool defaultOpenLast();
QString lastSessionDir();

/// Create/bind the session requested by the launcher and report the directory
/// the editor should open. On failure returns false with a user-facing error.
bool prepareSession(const LauncherRequest &request, const QString &widevideoExe,
                    QString *sessionDir, QString *projectName, QString *kind, QString *error);

/// Run the launcher `--launcher-smoke` scripted test and return the exit code.
int runSmoke(const QString &screenshotPath, const QString &widevideoExe);

} // namespace Launcher
