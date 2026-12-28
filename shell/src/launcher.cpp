#include "launcher.h"

#include "dialogs.h"
#include "icons.h"
#include "processutil.h"
#include "sessionhost.h"
#include "theme.h"

#include <QApplication>
#include <QCheckBox>
#include <QComboBox>
#include <QDateTime>
#include <QDesktopServices>
#include <QDialog>
#include <QDir>
#include <QDragEnterEvent>
#include <QDropEvent>
#include <QFile>
#include <QFileDialog>
#include <QFileInfo>
#include <QMimeData>
#include <QFormLayout>
#include <QFrame>
#include <QGuiApplication>
#include <QHBoxLayout>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QLabel>
#include <QLineEdit>
#include <QMenu>
#include <QMouseEvent>
#include <QPixmap>
#include <QProcess>
#include <QPushButton>
#include <QRegularExpression>
#include <QScrollArea>
#include <QSettings>
#include <QSignalBlocker>
#include <QSpinBox>
#include <QStackedWidget>
#include <QStandardPaths>
#include <QStyleHints>
#include <QTextStream>
#include <QTimer>
#include <QToolButton>
#include <QUrl>
#include <QVBoxLayout>

#ifdef Q_OS_WIN
#include <qt_windows.h>
#endif

#include <functional>

namespace {

constexpr int kMaxRecents = 10;

QString stampNow() {
    return QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss"));
}

QString absoluteCleanPath(const QString &path) {
    if (path.trimmed().isEmpty()) {
        return QString();
    }
    return QDir::cleanPath(QDir(path).absolutePath());
}

bool samePath(const QString &a, const QString &b) {
    return absoluteCleanPath(a).compare(absoluteCleanPath(b), Qt::CaseInsensitive) == 0;
}

QString kindLabel(const QString &kind) {
    if (kind == QLatin1String("template")) {
        return QStringLiteral("New project");
    }
    if (kind == QLatin1String("project")) {
        return QStringLiteral("Kdenlive project");
    }
    if (kind == QLatin1String("archive")) {
        return QStringLiteral("Restored archive");
    }
    return QStringLiteral("Session");
}

QString kindIconName(const QString &kind) {
    if (kind == QLatin1String("template")) {
        return QStringLiteral("clapperboard");
    }
    if (kind == QLatin1String("project")) {
        return QStringLiteral("film");
    }
    if (kind == QLatin1String("archive")) {
        return QStringLiteral("file-archive");
    }
    return QStringLiteral("folder-clock");
}

QString sessionDisplayName(const QString &dir) {
    QFile file(QDir(dir).filePath(QStringLiteral("session.json")));
    if (file.open(QIODevice::ReadOnly)) {
        const QJsonDocument doc = QJsonDocument::fromJson(file.readAll());
        if (doc.isObject()) {
            const QString name = doc.object().value(QStringLiteral("name")).toString().trimmed();
            if (!name.isEmpty()) {
                return name;
            }
        }
    }
    return QFileInfo(dir).fileName();
}

/// Recent row frame that supports double-click activation without needing a
/// separate Q_OBJECT subclass.
class RecentRow : public QFrame {
public:
    explicit RecentRow(QWidget *parent = nullptr) : QFrame(parent) {}
    std::function<void()> onActivate;

protected:
    void mouseDoubleClickEvent(QMouseEvent *event) override {
        if (event->button() == Qt::LeftButton && onActivate) {
            onActivate();
            return;
        }
        QFrame::mouseDoubleClickEvent(event);
    }
};

struct ResolutionChoice {
    int width;
    int height;
};

QList<ResolutionChoice> resolutionsForAspect(const QString &aspect) {
    if (aspect == QLatin1String("9:16")) {
        return {{2160, 3840}, {1080, 1920}, {720, 1280}};
    }
    if (aspect == QLatin1String("1:1")) {
        return {{2160, 2160}, {1080, 1080}, {720, 720}};
    }
    if (aspect == QLatin1String("4:5")) {
        return {{2160, 2700}, {1080, 1350}};
    }
    if (aspect == QLatin1String("21:9")) {
        return {{3440, 1440}, {2560, 1080}};
    }
    return {{3840, 2160}, {2560, 1440}, {1920, 1080}, {1280, 720}};
}

const QStringList &aspectChoices() {
    static const QStringList list{QStringLiteral("16:9"), QStringLiteral("9:16"),
                                  QStringLiteral("1:1"), QStringLiteral("4:5"),
                                  QStringLiteral("21:9")};
    return list;
}

const QList<int> &fpsChoices() {
    static const QList<int> list{24, 25, 30, 50, 60};
    return list;
}

bool isSupportedFrameRate(int num, int den) {
    if (num < 1 || num > 100000 || den < 1 || den > 1001) {
        return false;
    }
    // Keep the effective rate between 1 and 240 fps.
    return num >= den && num <= 240 * den;
}

int gcdInt(int a, int b) {
    a = qAbs(a);
    b = qAbs(b);
    while (b != 0) {
        const int t = a % b;
        a = b;
        b = t;
    }
    return a > 0 ? a : 1;
}

QString reducedAspect(int width, int height) {
    const int w = qMax(1, width);
    const int h = qMax(1, height);
    const int g = gcdInt(w, h);
    return QStringLiteral("%1:%2").arg(w / g).arg(h / g);
}

QString profileLabel(const LauncherProfile &profile) {
    const int den = profile.fpsDen > 0 ? profile.fpsDen : 1;
    if (den == 1) {
        return QStringLiteral("%1x%2 %3 fps").arg(profile.width).arg(profile.height).arg(profile.fps);
    }
    return QStringLiteral("%1x%2 %3/%4 fps")
        .arg(profile.width)
        .arg(profile.height)
        .arg(profile.fps)
        .arg(den);
}

class NewProjectDialog : public FramelessDialog {
public:
    NewProjectDialog(QWidget *parent, const QString &defaultDir, const QString &defaultTemplateId)
        : FramelessDialog(parent) {
        setObjectName(QStringLiteral("launcherNewDialog"));
        setWindowTitle(QStringLiteral("New Project"));
        setModal(true);
        setMinimumWidth(460);

        auto *layout = new QVBoxLayout(this);
        layout->setContentsMargins(22, 20, 22, 18);
        layout->setSpacing(12);

        auto *form = new QFormLayout();
        form->setHorizontalSpacing(12);
        form->setVerticalSpacing(10);

        m_name = new QLineEdit(QStringLiteral("Untitled"), this);
        m_name->setObjectName(QStringLiteral("projectName"));
        m_name->setAccessibleName(QStringLiteral("Project name"));
        m_name->setToolTip(QStringLiteral("Name shown in the editor and recent projects list"));
        form->addRow(QStringLiteral("Project name"), m_name);

        auto *folderRow = new QWidget(this);
        auto *folderLayout = new QHBoxLayout(folderRow);
        folderLayout->setContentsMargins(0, 0, 0, 0);
        folderLayout->setSpacing(6);
        m_folder = new QLineEdit(defaultDir, folderRow);
        m_folder->setObjectName(QStringLiteral("projectFolder"));
        m_folder->setAccessibleName(QStringLiteral("Project folder"));
        m_folder->setToolTip(QStringLiteral("Parent folder for the new session directory"));
        auto *browse = new QPushButton(QStringLiteral("Browse..."), folderRow);
        browse->setObjectName(QStringLiteral("projectBrowse"));
        Icons::setButtonIcon(browse, QStringLiteral("folder-open"), 16, true);
        browse->setToolTip(QStringLiteral("Choose the project folder"));
        browse->setAccessibleName(QStringLiteral("Browse project folder"));
        connect(browse, &QPushButton::clicked, this, [this] {
            const QString picked = QFileDialog::getExistingDirectory(
                this, QStringLiteral("Choose Project Folder"), m_folder->text());
            if (!picked.isEmpty()) {
                m_folder->setText(QDir::cleanPath(picked));
            }
        });
        folderLayout->addWidget(m_folder, 1);
        folderLayout->addWidget(browse);
        form->addRow(QStringLiteral("Folder"), folderRow);

        // Start from the default profile chosen in Settings.
        m_profile = new ProjectProfileFields(this, Launcher::defaultProjectProfile(defaultTemplateId),
                                             QStringLiteral("projectAspect"),
                                             QStringLiteral("projectResolution"),
                                             QStringLiteral("projectFps"));
        form->addRow(QStringLiteral("Aspect ratio"), m_profile->aspectField());
        form->addRow(QStringLiteral("Resolution"), m_profile->resolutionEditor());
        form->addRow(QStringLiteral("Frame rate"), m_profile->fpsEditor());

        layout->addLayout(form);

        m_error = new QLabel(this);
        m_error->setObjectName(QStringLiteral("launcherDialogError"));
        m_error->setWordWrap(true);
        m_error->hide();
        layout->addWidget(m_error);
        connect(m_name, &QLineEdit::textChanged, this, [this] { m_error->hide(); });
        connect(m_folder, &QLineEdit::textChanged, this, [this] { m_error->hide(); });

        auto *buttons = new QHBoxLayout();
        buttons->setContentsMargins(0, 4, 0, 0);
        buttons->addStretch(1);
        auto *cancel = new QPushButton(QStringLiteral("Cancel"), this);
        cancel->setObjectName(QStringLiteral("newProjectCancel"));
        auto *create = new QPushButton(QStringLiteral("Create Project"), this);
        create->setObjectName(QStringLiteral("newProjectCreate"));
        Icons::setButtonIcon(create, QStringLiteral("folder-plus"), 16, true, Theme::onAccentColor());
        create->setDefault(true);
        connect(cancel, &QPushButton::clicked, this, &QDialog::reject);
        connect(create, &QPushButton::clicked, this, &NewProjectDialog::accept);
        buttons->addWidget(cancel);
        buttons->addWidget(create);
        layout->addLayout(buttons);

        m_name->setFocus();
        m_name->selectAll();
    }

    LauncherRequest request() const { return m_request; }

    void accept() override {
        const QString name = m_name->text().trimmed();
        const QString folder = m_folder->text().trimmed();
        if (name.isEmpty()) {
            setError(QStringLiteral("Give the project a name."));
            m_name->setFocus();
            return;
        }
        if (folder.isEmpty()) {
            setError(QStringLiteral("Choose a folder for the session."));
            m_folder->setFocus();
            return;
        }
        const QString absoluteFolder = absoluteCleanPath(folder);
        if (!QDir().mkpath(absoluteFolder)) {
            setError(QStringLiteral("Cannot create the folder: %1").arg(QDir::toNativeSeparators(absoluteFolder)));
            m_folder->setFocus();
            return;
        }
        const LauncherProfile selected = m_profile->profile();
        const QString &aspect = selected.aspectRatio;
        const QStringList aspectParts = aspect.split(QLatin1Char(':'));
        const int aspectNum = aspectParts.size() == 2 ? aspectParts.at(0).toInt() : 16;
        const int aspectDen = aspectParts.size() == 2 ? aspectParts.at(1).toInt() : 9;
        const int width = selected.width;
        const int height = selected.height;
        const int fps = selected.fps;
        const int fpsDen = selected.fpsDen > 0 ? selected.fpsDen : 1;
        m_request = LauncherRequest();
        m_request.kind = LauncherRequest::Kind::NewFromTemplate;
        m_request.templateId = fpsDen == 1
            ? QStringLiteral("launcher-%1x%2-%3").arg(width).arg(height).arg(fps)
            : QStringLiteral("launcher-%1x%2-%3x%4").arg(width).arg(height).arg(fps).arg(fpsDen);
        m_request.templateLabel = profileLabel(selected);
        m_request.projectName = name;
        m_request.baseDir = absoluteFolder;
        m_request.aspectRatio = aspect;
        m_request.aspectNum = aspectNum;
        m_request.aspectDen = aspectDen;
        m_request.width = width;
        m_request.height = height;
        m_request.fpsNum = fps;
        m_request.fpsDen = fpsDen;
        QDialog::accept();
    }

private:
    void setError(const QString &message) {
        m_error->setText(message);
        m_error->setVisible(true);
    }

    QLineEdit *m_name = nullptr;
    QLineEdit *m_folder = nullptr;
    ProjectProfileFields *m_profile = nullptr;
    QLabel *m_error = nullptr;
    LauncherRequest m_request;
};

} // namespace

ProjectProfileFields::ProjectProfileFields(QWidget *parent, const LauncherProfile &seed,
                                           const QString &aspectName, const QString &resolutionName,
                                           const QString &fpsName)
    : m_seed(seed) {
    if (m_seed.fpsDen <= 0) {
        m_seed.fpsDen = 1;
    }

    m_aspect = new QComboBox(parent);
    m_aspect->setObjectName(aspectName);
    m_aspect->setAccessibleName(QStringLiteral("Aspect ratio"));
    m_aspect->addItems(aspectChoices());

    m_resolution = new QComboBox(parent);
    m_resolution->setObjectName(resolutionName);
    m_resolution->setAccessibleName(QStringLiteral("Resolution"));
    m_resolution->setToolTip(QStringLiteral("Frame size preset, or Custom to type width and height"));

    QString widthName = resolutionName;
    QString heightName = resolutionName;
    if (widthName.contains(QStringLiteral("Resolution"))) {
        widthName.replace(QStringLiteral("Resolution"), QStringLiteral("Width"));
        heightName.replace(QStringLiteral("Resolution"), QStringLiteral("Height"));
    } else {
        widthName += QStringLiteral("Width");
        heightName += QStringLiteral("Height");
    }
    m_width = new QSpinBox(parent);
    m_width->setObjectName(widthName);
    m_width->setAccessibleName(QStringLiteral("Custom width"));
    m_width->setToolTip(QStringLiteral("Frame width in pixels (16-16384)"));
    m_width->setRange(16, 16384);
    m_width->setValue(qBound(16, m_seed.width > 0 ? m_seed.width : 1920, 16384));
    m_width->setMinimumWidth(82);

    m_height = new QSpinBox(parent);
    m_height->setObjectName(heightName);
    m_height->setAccessibleName(QStringLiteral("Custom height"));
    m_height->setToolTip(QStringLiteral("Frame height in pixels (16-16384)"));
    m_height->setRange(16, 16384);
    m_height->setValue(qBound(16, m_seed.height > 0 ? m_seed.height : 1080, 16384));
    m_height->setMinimumWidth(82);

    m_customAspect = new QLabel(parent);
    m_customAspect->setObjectName(resolutionName + QStringLiteral("AspectHint"));
    m_customAspect->setAccessibleName(QStringLiteral("Custom aspect ratio"));

    m_sizeRow = new QWidget(parent);
    m_sizeRow->setObjectName(resolutionName + QStringLiteral("Custom"));
    auto *sizeLayout = new QHBoxLayout(m_sizeRow);
    sizeLayout->setContentsMargins(0, 0, 0, 0);
    sizeLayout->setSpacing(5);
    sizeLayout->addWidget(m_width, 1);
    sizeLayout->addWidget(new QLabel(QStringLiteral("x"), m_sizeRow), 0);
    sizeLayout->addWidget(m_height, 1);
    sizeLayout->addWidget(m_customAspect, 0);

    m_resolutionEditor = new QWidget(parent);
    m_resolutionEditor->setObjectName(resolutionName + QStringLiteral("Editor"));
    auto *resLayout = new QVBoxLayout(m_resolutionEditor);
    resLayout->setContentsMargins(0, 0, 0, 0);
    resLayout->setSpacing(4);
    resLayout->addWidget(m_resolution);
    resLayout->addWidget(m_sizeRow);

    m_fps = new QComboBox(parent);
    m_fps->setObjectName(fpsName);
    m_fps->setAccessibleName(QStringLiteral("Frame rate"));
    m_fps->setToolTip(QStringLiteral("Frame rate preset, or Custom to enter a rate as num/den (e.g. 30000/1001)"));
    for (int fps : fpsChoices()) {
        m_fps->addItem(QStringLiteral("%1 fps").arg(fps), fps);
        m_fps->setItemData(m_fps->count() - 1, 1, Qt::UserRole + 1);
    }
    m_fps->addItem(QStringLiteral("Custom..."), 0);
    m_fps->setItemData(m_fps->count() - 1, 0, Qt::UserRole + 1);

    m_fpsNum = new QSpinBox(parent);
    m_fpsNum->setObjectName(fpsName + QStringLiteral("Num"));
    m_fpsNum->setAccessibleName(QStringLiteral("Custom frame rate numerator"));
    m_fpsNum->setToolTip(QStringLiteral("Frame rate numerator (1-100000, e.g. 30000 with 1001 for 29.97 fps)"));
    m_fpsNum->setRange(1, 100000);
    m_fpsNum->setValue(qBound(1, m_seed.fps > 0 ? m_seed.fps : 30, 100000));
    m_fpsNum->setMinimumWidth(72);

    m_fpsDen = new QSpinBox(parent);
    m_fpsDen->setObjectName(fpsName + QStringLiteral("Den"));
    m_fpsDen->setAccessibleName(QStringLiteral("Custom frame rate denominator"));
    m_fpsDen->setToolTip(QStringLiteral("Frame rate denominator (1-1001)"));
    m_fpsDen->setRange(1, 1001);
    m_fpsDen->setValue(qBound(1, m_seed.fpsDen, 1001));
    m_fpsDen->setMinimumWidth(72);

    m_rateRow = new QWidget(parent);
    m_rateRow->setObjectName(fpsName + QStringLiteral("Custom"));
    auto *rateLayout = new QHBoxLayout(m_rateRow);
    rateLayout->setContentsMargins(0, 0, 0, 0);
    rateLayout->setSpacing(5);
    rateLayout->addWidget(m_fpsNum, 1);
    rateLayout->addWidget(new QLabel(QStringLiteral("/"), m_rateRow), 0);
    rateLayout->addWidget(m_fpsDen, 1);
    rateLayout->addWidget(new QLabel(QStringLiteral("fps"), m_rateRow), 0);
    rateLayout->addStretch(1);

    m_fpsEditor = new QWidget(parent);
    m_fpsEditor->setObjectName(fpsName + QStringLiteral("Editor"));
    auto *fpsLayout = new QVBoxLayout(m_fpsEditor);
    fpsLayout->setContentsMargins(0, 0, 0, 0);
    fpsLayout->setSpacing(4);
    fpsLayout->addWidget(m_fps);
    fpsLayout->addWidget(m_rateRow);

    const int aspectIndex = m_aspect->findText(m_seed.aspectRatio);
    m_aspect->setCurrentIndex(aspectIndex >= 0 ? aspectIndex : 0);

    const int presetFpsIndex = m_seed.fps > 0 ? m_fps->findData(m_seed.fps) : -1;
    const bool customFps = m_seed.fpsDen > 1 || presetFpsIndex < 0;
    m_fps->setCurrentIndex(customFps ? m_fps->count() - 1 : presetFpsIndex);

    populateResolutions(m_aspect->currentText());
    bool seedIsPreset = false;
    for (int i = 0; i < m_resolution->count(); ++i) {
        if (m_resolution->itemData(i, Qt::UserRole).toInt() == m_seed.width
            && m_resolution->itemData(i, Qt::UserRole + 1).toInt() == m_seed.height) {
            seedIsPreset = true;
            break;
        }
    }
    if (!seedIsPreset && m_seed.width >= 16 && m_seed.height >= 16) {
        m_resolution->setCurrentIndex(m_resolution->count() - 1);
    }

    QObject::connect(m_aspect, &QComboBox::currentIndexChanged, m_aspect, [this](int) {
        if (m_aspect->currentData().toString() == QLatin1String("custom")) {
            return;
        }
        m_baseAspect = m_aspect->currentText();
        populateResolutions(m_aspect->currentText());
        updateCustomRows();
    });
    QObject::connect(m_resolution, &QComboBox::currentIndexChanged, m_resolution, [this](int) {
        updateCustomRows();
    });
    QObject::connect(m_fps, &QComboBox::currentIndexChanged, m_fps, [this](int) {
        updateCustomRows();
    });
    QObject::connect(m_width, QOverload<int>::of(&QSpinBox::valueChanged), m_width, [this](int) {
        updateCustomAspect();
    });
    QObject::connect(m_height, QOverload<int>::of(&QSpinBox::valueChanged), m_height, [this](int) {
        updateCustomAspect();
    });
    updateCustomRows();
}

QComboBox *ProjectProfileFields::aspectField() const { return m_aspect; }
QComboBox *ProjectProfileFields::resolutionField() const { return m_resolution; }
QComboBox *ProjectProfileFields::fpsField() const { return m_fps; }
QWidget *ProjectProfileFields::resolutionEditor() const { return m_resolutionEditor; }
QWidget *ProjectProfileFields::fpsEditor() const { return m_fpsEditor; }

void ProjectProfileFields::setProfile(const LauncherProfile &profile) {
    const QSignalBlocker aspectBlocker(m_aspect);
    const QSignalBlocker resolutionBlocker(m_resolution);
    const QSignalBlocker fpsBlocker(m_fps);
    const QSignalBlocker widthBlocker(m_width);
    const QSignalBlocker heightBlocker(m_height);
    m_baseAspect.clear();

    const int aspectIndex = m_aspect->findText(profile.aspectRatio);
    m_aspect->setCurrentIndex(aspectIndex >= 0 ? aspectIndex : 0);
    populateResolutions(m_aspect->currentText());

    int resIndex = -1;
    for (int i = 0; i < m_resolution->count(); ++i) {
        if (m_resolution->itemData(i, Qt::UserRole).toInt() == profile.width
            && m_resolution->itemData(i, Qt::UserRole + 1).toInt() == profile.height) {
            resIndex = i;
            break;
        }
    }
    if (resIndex < 0) {
        if (profile.width >= 16 && profile.width <= 16384
            && profile.height >= 16 && profile.height <= 16384) {
            m_width->setValue(profile.width);
            m_height->setValue(profile.height);
            resIndex = m_resolution->count() - 1;
        } else {
            resIndex = qMin(1, m_resolution->count() - 1);
        }
    }
    m_resolution->setCurrentIndex(resIndex);

    const int fpsDen = profile.fpsDen > 0 ? profile.fpsDen : 1;
    const int fpsIndex = (fpsDen == 1 && profile.fps > 0) ? m_fps->findData(profile.fps) : -1;
    if (fpsIndex >= 0) {
        m_fps->setCurrentIndex(fpsIndex);
    } else {
        if (profile.fps > 0) {
            m_fpsNum->setValue(qBound(1, profile.fps, 100000));
        }
        m_fpsDen->setValue(qBound(1, fpsDen, 1001));
        m_fps->setCurrentIndex(m_fps->count() - 1);
    }
    updateCustomRows();
}

bool ProjectProfileFields::resolutionIsCustom() const {
    return m_resolution && m_resolution->count() > 0 && m_resolution->currentIndex() >= 0
        && m_resolution->currentData(Qt::UserRole).toInt() <= 0;
}

bool ProjectProfileFields::fpsIsCustom() const {
    return m_fps && m_fps->count() > 0 && m_fps->currentIndex() >= 0
        && m_fps->currentData(Qt::UserRole).toInt() <= 0;
}

void ProjectProfileFields::updateCustomRows() {
    if (m_sizeRow) {
        m_sizeRow->setVisible(resolutionIsCustom());
    }
    if (m_rateRow) {
        m_rateRow->setVisible(fpsIsCustom());
    }
    updateCustomAspect();
}

void ProjectProfileFields::updateCustomAspect() {
    if (!m_aspect) {
        return;
    }
    const bool custom = resolutionIsCustom();
    const QSignalBlocker blocker(m_aspect);
    // Drop a previously added dynamic aspect entry.
    for (int i = m_aspect->count() - 1; i >= 0; --i) {
        if (m_aspect->itemData(i).toString() == QLatin1String("custom")) {
            m_aspect->removeItem(i);
        }
    }
    if (custom && m_width && m_height && m_customAspect) {
        if (m_baseAspect.isEmpty()) {
            m_baseAspect = m_aspect->currentText();
        }
        const QString derived = reducedAspect(m_width->value(), m_height->value());
        m_customAspect->setText(QStringLiteral("(%1)").arg(derived));
        int match = m_aspect->findText(derived);
        if (match < 0) {
            m_aspect->addItem(derived, QStringLiteral("custom"));
            match = m_aspect->count() - 1;
        }
        m_aspect->setCurrentIndex(match);
    } else {
        if (m_customAspect) {
            m_customAspect->clear();
        }
        if (!m_baseAspect.isEmpty()) {
            const int baseIndex = m_aspect->findText(m_baseAspect);
            if (baseIndex >= 0) {
                m_aspect->setCurrentIndex(baseIndex);
            }
            m_baseAspect.clear();
        }
        if (m_aspect->currentIndex() < 0 && m_aspect->count() > 0) {
            m_aspect->setCurrentIndex(0);
        }
    }
}

LauncherProfile ProjectProfileFields::profile() const {
    LauncherProfile out;
    if (resolutionIsCustom()) {
        out.width = m_width->value();
        out.height = m_height->value();
        out.aspectRatio = reducedAspect(out.width, out.height);
    } else {
        out.aspectRatio = m_aspect->currentText();
        out.width = m_resolution->currentData(Qt::UserRole).toInt();
        out.height = m_resolution->currentData(Qt::UserRole + 1).toInt();
    }
    if (fpsIsCustom()) {
        out.fps = m_fpsNum->value();
        out.fpsDen = m_fpsDen->value();
    } else {
        out.fps = m_fps->currentData(Qt::UserRole).toInt();
        out.fpsDen = 1;
    }
    return out;
}

void ProjectProfileFields::populateResolutions(const QString &aspect) {
    const QSignalBlocker blocker(m_resolution);
    m_resolution->clear();
    const QList<ResolutionChoice> choices = resolutionsForAspect(aspect);
    int preferred = -1;
    const int presetCount = choices.size();
    for (int i = 0; i < presetCount; ++i) {
        const ResolutionChoice &choice = choices.at(i);
        m_resolution->addItem(QStringLiteral("%1 x %2").arg(choice.width).arg(choice.height),
                              choice.width);
        m_resolution->setItemData(i, choice.height, Qt::UserRole + 1);
        if (choice.width == m_seed.width && choice.height == m_seed.height) {
            preferred = i;
        }
    }
    m_resolution->addItem(QStringLiteral("Custom..."), 0);
    m_resolution->setItemData(presetCount, 0, Qt::UserRole + 1);
    if (preferred < 0 && presetCount > 0) {
        preferred = qMin(1, presetCount - 1);
    }
    m_resolution->setCurrentIndex(preferred >= 0 ? preferred : presetCount);
}

namespace Launcher {

const QList<LauncherTemplate> &templates() {
    static const QList<LauncherTemplate> list{
        {QStringLiteral("vertical-1080p30"), QStringLiteral("Vertical Social 1080p 30 fps"),
         QStringLiteral("1080x1920 portrait timeline for Reels, Shorts and TikTok at 30 fps"),
         QStringLiteral("9:16"), 1080, 1920, 30, 1},
        {QStringLiteral("vertical-1080p60"), QStringLiteral("Vertical Social 1080p 60 fps"),
         QStringLiteral("1080x1920 portrait timeline for Reels, Shorts and TikTok at 60 fps"),
         QStringLiteral("9:16"), 1080, 1920, 60, 1},
        {QStringLiteral("cinematic-4k24"), QStringLiteral("Cinematic 4K 24 fps"),
         QStringLiteral("3840x2160 cinematic timeline at 24 fps"),
         QStringLiteral("16:9"), 3840, 2160, 24, 1},
        {QStringLiteral("youtube-4k60"), QStringLiteral("YouTube 4K 60 fps"),
         QStringLiteral("3840x2160 landscape timeline for YouTube at 60 fps"),
         QStringLiteral("16:9"), 3840, 2160, 60, 1},
        {QStringLiteral("podcast-1080p30"), QStringLiteral("Podcast 1080p 30 fps"),
         QStringLiteral("1920x1080 multi-track timeline for podcast recordings at 30 fps"),
         QStringLiteral("16:9"), 1920, 1080, 30, 1},
        {QStringLiteral("hd-1080p25"), QStringLiteral("HD 1080p 25 fps"),
         QStringLiteral("1920x1080 timeline at 25 fps for HD broadcast and general editing"),
         QStringLiteral("16:9"), 1920, 1080, 25, 1},
    };
    return list;
}

QString templateIdForProfile(const LauncherProfile &profile) {
    const int fpsDen = profile.fpsDen > 0 ? profile.fpsDen : 1;
    for (const LauncherTemplate &tpl : templates()) {
        if (tpl.aspectRatio == profile.aspectRatio && tpl.width == profile.width
            && tpl.height == profile.height && tpl.fpsNum == profile.fps
            && tpl.fpsDen == fpsDen) {
            return tpl.id;
        }
    }
    if (fpsDen == 1) {
        return QStringLiteral("launcher-%1x%2-%3")
            .arg(profile.width)
            .arg(profile.height)
            .arg(profile.fps);
    }
    return QStringLiteral("launcher-%1x%2-%3x%4")
        .arg(profile.width)
        .arg(profile.height)
        .arg(profile.fps)
        .arg(fpsDen);
}

QString sanitizeName(const QString &raw) {
    QString name = raw.trimmed();
    name.replace(QRegularExpression(QStringLiteral("[<>:\"/\\\\|?*\\x00-\\x1f]")), QStringLiteral("-"));
    name.replace(QRegularExpression(QStringLiteral("\\s+")), QStringLiteral("-"));
    name.remove(QRegularExpression(QStringLiteral("-{2,}")));
    name.remove(QRegularExpression(QStringLiteral("^[.-]+|[. -]+$")));
    if (name.isEmpty()) {
        name = QStringLiteral("project");
    }
    if (name.size() > 60) {
        name = name.left(60);
        name.remove(QRegularExpression(QStringLiteral("[. -]+$")));
    }
    static const QStringList reserved{
        QStringLiteral("CON"), QStringLiteral("PRN"), QStringLiteral("AUX"), QStringLiteral("NUL"),
        QStringLiteral("COM1"), QStringLiteral("COM2"), QStringLiteral("COM3"), QStringLiteral("COM4"),
        QStringLiteral("COM5"), QStringLiteral("COM6"), QStringLiteral("COM7"), QStringLiteral("COM8"),
        QStringLiteral("COM9"), QStringLiteral("LPT1"), QStringLiteral("LPT2"), QStringLiteral("LPT3"),
        QStringLiteral("LPT4"), QStringLiteral("LPT5"), QStringLiteral("LPT6"), QStringLiteral("LPT7"),
        QStringLiteral("LPT8"), QStringLiteral("LPT9")};
    if (reserved.contains(name, Qt::CaseInsensitive)) {
        name += QStringLiteral("-project");
    }
    return name;
}

QString uniqueDir(const QString &baseDir, const QString &name) {
    const QString base = absoluteCleanPath(baseDir);
    QDir().mkpath(base);
    const QString safe = name.trimmed().isEmpty() ? QStringLiteral("session") : name.trimmed();
    QString candidate = QDir(base).filePath(safe);
    for (int n = 2; QFileInfo::exists(candidate); ++n) {
        candidate = QDir(base).filePath(QStringLiteral("%1-%2").arg(safe).arg(n));
    }
    return candidate;
}

QString appSessionsRoot() {
    const QString root = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation)
        + QStringLiteral("/sessions");
    QDir().mkpath(root);
    return root;
}

QList<RecentProject> loadRecents() {
    QList<RecentProject> result;
    QSettings settings;
    const QString raw = settings.value(QStringLiteral("launcher/recents")).toString();
    if (raw.trimmed().isEmpty()) {
        return result;
    }
    const QJsonDocument doc = QJsonDocument::fromJson(raw.toUtf8());
    if (!doc.isArray()) {
        return result;
    }
    const QJsonArray array = doc.array();
    for (const QJsonValue &value : array) {
        const QJsonObject obj = value.toObject();
        const QString dir = obj.value(QStringLiteral("sessionDir")).toString().trimmed();
        if (dir.isEmpty()) {
            continue;
        }
        RecentProject recent;
        recent.sessionDir = absoluteCleanPath(dir);
        recent.name = obj.value(QStringLiteral("name")).toString().trimmed();
        if (recent.name.isEmpty()) {
            recent.name = QFileInfo(recent.sessionDir).fileName();
        }
        recent.kind = obj.value(QStringLiteral("kind")).toString().trimmed();
        if (recent.kind.isEmpty()) {
            recent.kind = QStringLiteral("session");
        }
        recent.lastOpened = static_cast<qint64>(obj.value(QStringLiteral("lastOpened")).toDouble());
        bool duplicate = false;
        for (const RecentProject &existing : result) {
            if (samePath(existing.sessionDir, recent.sessionDir)) {
                duplicate = true;
                break;
            }
        }
        if (!duplicate) {
            result.append(recent);
        }
        if (result.size() >= kMaxRecents) {
            break;
        }
    }
    return result;
}

void saveRecents(const QList<RecentProject> &recents) {
    QJsonArray array;
    int count = 0;
    for (const RecentProject &recent : recents) {
        if (recent.sessionDir.trimmed().isEmpty() || count >= kMaxRecents) {
            continue;
        }
        QJsonObject obj;
        obj.insert(QStringLiteral("name"), recent.name);
        obj.insert(QStringLiteral("sessionDir"), recent.sessionDir);
        obj.insert(QStringLiteral("kind"), recent.kind);
        obj.insert(QStringLiteral("lastOpened"), static_cast<double>(recent.lastOpened));
        array.append(obj);
        ++count;
    }
    QSettings settings;
    settings.setValue(QStringLiteral("launcher/recents"),
                      QString::fromUtf8(QJsonDocument(array).toJson(QJsonDocument::Compact)));
    settings.sync();
}

void addRecent(const QString &name, const QString &sessionDir, const QString &kind) {
    const QString dir = absoluteCleanPath(sessionDir);
    if (dir.isEmpty()) {
        return;
    }
    QList<RecentProject> recents = loadRecents();
    for (int i = recents.size() - 1; i >= 0; --i) {
        if (samePath(recents.at(i).sessionDir, dir)) {
            recents.removeAt(i);
        }
    }
    RecentProject recent;
    recent.name = name.trimmed().isEmpty() ? QFileInfo(dir).fileName() : name.trimmed();
    recent.sessionDir = dir;
    recent.kind = kind.trimmed().isEmpty() ? QStringLiteral("session") : kind.trimmed();
    recent.lastOpened = QDateTime::currentSecsSinceEpoch();
    recents.prepend(recent);
    while (recents.size() > kMaxRecents) {
        recents.removeLast();
    }
    saveRecents(recents);
}

void removeRecent(const QString &sessionDir) {
    QList<RecentProject> recents = loadRecents();
    for (int i = recents.size() - 1; i >= 0; --i) {
        if (samePath(recents.at(i).sessionDir, sessionDir)) {
            recents.removeAt(i);
        }
    }
    saveRecents(recents);
}

bool recentExists(const RecentProject &recent) {
    return !recent.sessionDir.trimmed().isEmpty() && QFileInfo::exists(recent.sessionDir)
        && QFileInfo(recent.sessionDir).isDir();
}

bool recentNeedsRecovery(const RecentProject &recent) {
    if (!recentExists(recent)) {
        return false;
    }
    const QDir dir(recent.sessionDir);
    const QDir backups(dir.filePath(QStringLiteral("backups")));
    if (backups.exists()) {
        const QStringList files = backups.entryList(QDir::Files | QDir::NoDotAndDotDot);
        if (!files.isEmpty()) {
            return true;
        }
    }
    // A journal that advanced past the autosave marker means the last edit was
    // not captured by autosave. Older shells only wrote backups, so either
    // signal is enough to surface the Recovery badge.
    QFile autosave(dir.filePath(QStringLiteral("autosave.json")));
    if (autosave.open(QIODevice::ReadOnly)) {
        const QJsonDocument doc = QJsonDocument::fromJson(autosave.readAll());
        if (doc.isObject() && doc.object().value(QStringLiteral("revision")).isDouble()) {
            const qint64 autosaveRevision = static_cast<qint64>(
                doc.object().value(QStringLiteral("revision")).toDouble());
            QFile journal(dir.filePath(QStringLiteral("journal.jsonl")));
            if (journal.open(QIODevice::ReadOnly)) {
                qint64 lastApplied = -1;
                while (!journal.atEnd()) {
                    const QByteArray line = journal.readLine().trimmed();
                    if (line.isEmpty()) {
                        continue;
                    }
                    const QJsonDocument entry = QJsonDocument::fromJson(line);
                    if (entry.isObject() && entry.object().value(QStringLiteral("applied_revision")).isDouble()) {
                        lastApplied = qMax(lastApplied, static_cast<qint64>(
                            entry.object().value(QStringLiteral("applied_revision")).toDouble()));
                    }
                }
                if (lastApplied > autosaveRevision) {
                    return true;
                }
            }
        }
    }
    return false;
}

QString defaultProjectDir() {
    const QString saved = QSettings().value(QStringLiteral("launcher/defaultDir")).toString().trimmed();
    if (!saved.isEmpty()) {
        return QDir::cleanPath(saved);
    }
    QString docs = QStandardPaths::writableLocation(QStandardPaths::DocumentsLocation);
    if (docs.isEmpty()) {
        docs = QDir::homePath();
    }
    return QDir(docs).filePath(QStringLiteral("wide.video"));
}

QString defaultTemplateId() {
    const QString saved = QSettings().value(QStringLiteral("launcher/defaultTemplate")).toString().trimmed();
    for (const LauncherTemplate &tpl : templates()) {
        if (tpl.id == saved) {
            return saved;
        }
    }
    if (saved.startsWith(QStringLiteral("launcher-"))) {
        return saved;
    }
    return templates().first().id;
}

LauncherProfile defaultProjectProfile(const QString &templateId) {
    const QString requested = templateId.trimmed();
    for (const LauncherTemplate &tpl : templates()) {
        if (tpl.id == requested) {
            return LauncherProfile{tpl.aspectRatio, tpl.width, tpl.height, tpl.fpsNum};
        }
    }
    // No built-in template matched, so this is the saved custom profile from
    // Launcher Settings or the New Project dialog.
    const QSettings settings;
    const QString aspect = settings.value(QStringLiteral("launcher/defaultAspect")).toString().trimmed();
    const int width = settings.value(QStringLiteral("launcher/defaultWidth")).toInt();
    const int height = settings.value(QStringLiteral("launcher/defaultHeight")).toInt();
    const int fps = settings.value(QStringLiteral("launcher/defaultFps")).toInt();
    int fpsDen = settings.value(QStringLiteral("launcher/defaultFpsDen"), 1).toInt();
    if (fpsDen <= 0) {
        fpsDen = 1;
    }
    if (!aspect.isEmpty() && width >= 16 && width <= 16384 && height >= 16 && height <= 16384
        && isSupportedFrameRate(fps, fpsDen)) {
        return LauncherProfile{aspect, width, height, fps, fpsDen};
    }
    if (requested.isEmpty()) {
        const QString savedTemplate = defaultTemplateId();
        for (const LauncherTemplate &tpl : templates()) {
            if (tpl.id == savedTemplate) {
                return LauncherProfile{tpl.aspectRatio, tpl.width, tpl.height, tpl.fpsNum};
            }
        }
    }
    if (!templates().isEmpty()) {
        const LauncherTemplate &first = templates().first();
        return LauncherProfile{first.aspectRatio, first.width, first.height, first.fpsNum};
    }
    return LauncherProfile{QStringLiteral("16:9"), 1920, 1080, 25};
}

QString savedWidevideoPath() {
    return QSettings().value(QStringLiteral("launcher/widevideoExe")).toString().trimmed();
}

bool defaultSkipLauncher() {
    return QSettings().value(QStringLiteral("launcher/skip"), false).toBool();
}

bool defaultOpenLast() {
    return QSettings().value(QStringLiteral("launcher/openLast"), false).toBool();
}

QString lastSessionDir() {
    const QList<RecentProject> recents = loadRecents();
    for (const RecentProject &recent : recents) {
        if (recentExists(recent)) {
            return recent.sessionDir;
        }
    }
    return QString();
}

bool prepareSession(const LauncherRequest &request, const QString &widevideoExe,
                    QString *sessionDir, QString *projectName, QString *kind, QString *error) {
    auto fail = [error](const QString &message) {
        if (error) {
            *error = message;
        }
        return false;
    };
    auto succeed = [sessionDir, projectName, kind](const QString &dir, const QString &name,
                                                   const QString &sessionKind) {
        if (sessionDir) {
            *sessionDir = QDir::cleanPath(dir);
        }
        if (projectName) {
            *projectName = name;
        }
        if (kind) {
            *kind = sessionKind;
        }
        return true;
    };

    switch (request.kind) {
    case LauncherRequest::Kind::NewFromTemplate: {
        const QString name = request.projectName.trimmed().isEmpty()
            ? QStringLiteral("Untitled")
            : request.projectName.trimmed();
        QString templateId = request.templateId;
        // The New Project dialog picks an aspect ratio, resolution and frame
        // rate. Those explicit profile fields are turned into a template JSON
        // document and handed to `widevideo session new --template-file`.
        const bool customProfile = request.width > 0 && request.height > 0 && request.fpsNum > 0;
        if (!customProfile) {
            bool knownTemplate = false;
            for (const LauncherTemplate &tpl : templates()) {
                if (tpl.id == templateId) {
                    knownTemplate = true;
                    break;
                }
            }
            if (!knownTemplate) {
                return fail(QStringLiteral("Unknown project template \"%1\".").arg(templateId));
            }
        } else {
            if (request.width < 16 || request.width > 16384 || request.height < 16 || request.height > 16384) {
                return fail(QStringLiteral("Resolution %1x%2 is outside the supported range.")
                                .arg(request.width).arg(request.height));
            }
            const int fpsDen = request.fpsDen > 0 ? request.fpsDen : 1;
            if (!isSupportedFrameRate(request.fpsNum, fpsDen)) {
                return fail(QStringLiteral("Frame rate %1/%2 is outside the supported range.")
                                .arg(request.fpsNum).arg(fpsDen));
            }
        }
        const QString base = request.baseDir.trimmed().isEmpty()
            ? defaultProjectDir()
            : absoluteCleanPath(request.baseDir);
        if (!QDir().mkpath(base)) {
            return fail(QStringLiteral("Cannot create the project folder: %1")
                            .arg(QDir::toNativeSeparators(base)));
        }
        const QString dirName = QStringLiteral("%1-%2").arg(sanitizeName(name), stampNow());
        const QString dir = uniqueDir(base, dirName);
        QString createError;
        bool created = false;
        if (customProfile) {
            int aspectNum = request.aspectNum;
            int aspectDen = request.aspectDen;
            if (aspectNum <= 0 || aspectDen <= 0) {
                int a = request.width;
                int b = request.height;
                while (b != 0) {
                    const int t = a % b;
                    a = b;
                    b = t;
                }
                aspectNum = a > 0 ? request.width / a : request.width;
                aspectDen = a > 0 ? request.height / a : request.height;
            }
            QString safeId = request.templateId.trimmed();
            if (safeId.isEmpty() || safeId.size() > 64) {
                safeId = QStringLiteral("custom");
            }
            for (int i = 0; i < safeId.size(); ++i) {
                const QChar c = safeId.at(i);
                if (!(c.isLetterOrNumber() && c.unicode() < 128) && c != QLatin1Char('-')
                    && c != QLatin1Char('_')) {
                    safeId[i] = QLatin1Char('-');
                }
            }
            const int fpsDen = request.fpsDen > 0 ? request.fpsDen : 1;
            const QString label = profileLabel(LauncherProfile{
                request.aspectRatio, request.width, request.height, request.fpsNum, fpsDen});
            QJsonObject frameRate;
            frameRate.insert(QStringLiteral("num"), request.fpsNum);
            frameRate.insert(QStringLiteral("den"), fpsDen);
            QJsonObject profile;
            profile.insert(QStringLiteral("width"), request.width);
            profile.insert(QStringLiteral("height"), request.height);
            profile.insert(QStringLiteral("frame_rate"), frameRate);
            profile.insert(QStringLiteral("progressive"), true);
            profile.insert(QStringLiteral("sample_aspect_num"), 1);
            profile.insert(QStringLiteral("sample_aspect_den"), 1);
            profile.insert(QStringLiteral("display_aspect_num"), aspectNum);
            profile.insert(QStringLiteral("display_aspect_den"), aspectDen);
            profile.insert(QStringLiteral("colorspace"), 709);
            profile.insert(QStringLiteral("description"), label);
            auto makeTrack = [](const QString &kind, const QString &trackName, int height) {
                QJsonObject track;
                track.insert(QStringLiteral("kind"), kind);
                track.insert(QStringLiteral("name"), trackName);
                track.insert(QStringLiteral("height"), height);
                return track;
            };
            QJsonArray tracks;
            tracks.append(makeTrack(QStringLiteral("audio"), QStringLiteral("Audio 1"), 50));
            tracks.append(makeTrack(QStringLiteral("audio"), QStringLiteral("Audio 2"), 50));
            tracks.append(makeTrack(QStringLiteral("video"), QStringLiteral("Video 1"), 67));
            tracks.append(makeTrack(QStringLiteral("video"), QStringLiteral("Video 2"), 67));
            QJsonObject tpl;
            tpl.insert(QStringLiteral("id"), safeId);
            tpl.insert(QStringLiteral("name"), label);
            tpl.insert(QStringLiteral("description"),
                       QStringLiteral("%1 timeline").arg(label));
            tpl.insert(QStringLiteral("profile"), profile);
            tpl.insert(QStringLiteral("tracks"), tracks);
            tpl.insert(QStringLiteral("render_preset"), QStringLiteral("mp4_h264_high"));
            created = SessionHost::createSessionFromTemplateFile(
                widevideoExe, QString::fromUtf8(QJsonDocument(tpl).toJson(QJsonDocument::Indented)),
                name, dir, &createError);
        } else {
            created = SessionHost::createSessionFromTemplate(widevideoExe, templateId, name, dir,
                                                             &createError);
        }
        if (!created) {
            return fail(createError.isEmpty()
                            ? QStringLiteral("Could not create the new project session.")
                            : createError);
        }
        return succeed(dir, name, QStringLiteral("template"));
    }
    case LauncherRequest::Kind::OpenProject: {
        const QString source = absoluteCleanPath(request.path);
        if (!QFileInfo::exists(source) || !QFileInfo(source).isFile()) {
            return fail(QStringLiteral("Project file not found: %1").arg(QDir::toNativeSeparators(source)));
        }
        const QFileInfo info(source);
        const QString name = request.projectName.trimmed().isEmpty()
            ? info.completeBaseName()
            : request.projectName.trimmed();
        const QString dirName = QStringLiteral("%1-%2").arg(sanitizeName(name), stampNow());
        const QString dir = uniqueDir(appSessionsRoot(), dirName);
        QString createError;
        if (!SessionHost::createSession(widevideoExe, source, dir, &createError)) {
            return fail(createError.isEmpty()
                            ? QStringLiteral("Could not create a session from the project.")
                            : createError);
        }
        return succeed(dir, name, QStringLiteral("project"));
    }
    case LauncherRequest::Kind::OpenSession: {
        const QString dir = absoluteCleanPath(request.path);
        if (!QDir(dir).exists()) {
            return fail(QStringLiteral("Session folder not found: %1").arg(QDir::toNativeSeparators(dir)));
        }
        if (!QFileInfo::exists(QDir(dir).filePath(QStringLiteral("session.json")))) {
            return fail(QStringLiteral("That folder is not an wide.video session (session.json was not found)."));
        }
        const QString name = request.projectName.trimmed().isEmpty()
            ? sessionDisplayName(dir)
            : request.projectName.trimmed();
        return succeed(dir, name, QStringLiteral("session"));
    }
    case LauncherRequest::Kind::RestoreArchive: {
        const QString archive = absoluteCleanPath(request.path);
        if (!QFileInfo::exists(archive) || !QFileInfo(archive).isFile()) {
            return fail(QStringLiteral("Project archive not found: %1").arg(QDir::toNativeSeparators(archive)));
        }
        const QString outDir = uniqueDir(appSessionsRoot(),
                                         QStringLiteral("restore-archive-%1").arg(stampNow()));
        QString restoreError;
        if (!SessionHost::restoreArchive(widevideoExe, archive, outDir, &restoreError)) {
            return fail(restoreError.isEmpty()
                            ? QStringLiteral("Could not restore the project archive.")
                            : restoreError);
        }
        const QString baseName = QFileInfo(archive).completeBaseName();
        const QString name = request.projectName.trimmed().isEmpty()
            ? (baseName.isEmpty() ? QStringLiteral("Restored archive") : baseName)
            : request.projectName.trimmed();
        return succeed(outDir, name, QStringLiteral("archive"));
    }
    case LauncherRequest::Kind::None:
    default:
        return fail(QStringLiteral("No project or session was selected."));
    }
}

} // namespace Launcher

LauncherWindow::LauncherWindow(QWidget *parent) : QWidget(parent) {
    setObjectName(QStringLiteral("launcherWindow"));
    setAttribute(Qt::WA_StyledBackground, true);
    setWindowTitle(QStringLiteral("wide.video"));
    // Dropping a project, archive or session folder on the launcher opens it.
    setAcceptDrops(true);
    // Frameless like the editor, with the same traffic-light strip on top.
    setWindowFlag(Qt::FramelessWindowHint, true);
    resize(760, 558);
    setMinimumSize(720, 518);
    if (auto *app = qobject_cast<QApplication *>(QCoreApplication::instance())) {
        Theme::applyStored(*app);
    }
    if (QStyleHints *hints = QGuiApplication::styleHints()) {
        connect(hints, &QStyleHints::colorSchemeChanged, this, [this](Qt::ColorScheme) {
            if (Theme::storedPreference() != QLatin1String("system")) {
                return;
            }
            if (auto *app = qobject_cast<QApplication *>(QCoreApplication::instance())) {
                Theme::applyPreference(*app, QStringLiteral("system"), Theme::compactDensity());
            }
            update();
        });
    }
    buildUi();
    updateSkipCheckbox();
    reloadRecents();
}

void LauncherWindow::setWidevideoPath(const QString &path) {
    m_widevideoPath = path;
}

void LauncherWindow::buildUi() {
    auto *root = new QVBoxLayout(this);
    root->setContentsMargins(0, 0, 0, 0);
    root->setSpacing(0);

    // The launcher header already names the app, so the bar stays textless
    // like the editor strip and only carries the window controls.
    auto *titleBar = new WindowTitleBar(nullptr, this);
    titleBar->setAccessibleName(QStringLiteral("Launcher title bar"));
    root->addWidget(titleBar);

    auto *header = new QWidget(this);
    header->setObjectName(QStringLiteral("launcherHeader"));
    header->setAttribute(Qt::WA_StyledBackground, true);
    auto *headerLayout = new QHBoxLayout(header);
    headerLayout->setContentsMargins(24, 18, 24, 18);
    headerLayout->setSpacing(12);

    auto *logo = new QLabel(header);
    logo->setObjectName(QStringLiteral("launcherLogo"));
    logo->setPixmap(QPixmap(QStringLiteral(":/app.png"))
                        .scaled(36, 36, Qt::KeepAspectRatio, Qt::SmoothTransformation));
    logo->setFixedSize(40, 40);
    logo->setAlignment(Qt::AlignCenter);
    logo->setAccessibleName(QStringLiteral("wide.video"));
    headerLayout->addWidget(logo, 0, Qt::AlignVCenter);

    auto *title = new QLabel(QStringLiteral("wide.video"), header);
    title->setObjectName(QStringLiteral("launcherTitle"));
    headerLayout->addWidget(title, 1);

    auto *reopenButton = new QToolButton(header);
    reopenButton->setObjectName(QStringLiteral("launcherReopenRecent"));
    reopenButton->setText(QStringLiteral("Reopen Recent"));
    reopenButton->setToolTip(QStringLiteral("Reopen one of the most recent sessions"));
    reopenButton->setAccessibleName(QStringLiteral("Reopen Recent"));
    reopenButton->setAccessibleDescription(QStringLiteral("Reopen one of the most recent sessions"));
    reopenButton->setPopupMode(QToolButton::InstantPopup);
    reopenButton->setToolButtonStyle(Qt::ToolButtonTextOnly);
    reopenButton->setCursor(Qt::PointingHandCursor);
    m_reopenMenu = new QMenu(reopenButton);
    m_reopenMenu->setObjectName(QStringLiteral("launcherReopenMenu"));
    m_reopenMenu->setToolTip(QStringLiteral("Reopen one of the most recent sessions"));
    connect(m_reopenMenu, &QMenu::aboutToShow, this, &LauncherWindow::rebuildReopenMenu);
    reopenButton->setMenu(m_reopenMenu);
    headerLayout->addWidget(reopenButton, 0, Qt::AlignVCenter);

    auto *btnSettings = new QPushButton(header);
    btnSettings->setObjectName(QStringLiteral("launcherSettings"));
    btnSettings->setProperty("iconOnly", true);
    btnSettings->setFixedSize(32, 30);
    Icons::setButtonIcon(btnSettings, QStringLiteral("settings"), 17, true);
    btnSettings->setToolTip(QStringLiteral("Settings: launcher defaults, default project profile, appearance and widevideo path (Ctrl+,)"));
    btnSettings->setAccessibleName(QStringLiteral("Settings"));
    btnSettings->setShortcut(QKeySequence(QStringLiteral("Ctrl+,")));
    connect(btnSettings, &QPushButton::clicked, this, &LauncherWindow::chooseSettings);
    headerLayout->addWidget(btnSettings, 0, Qt::AlignVCenter);
    root->addWidget(header);

    auto *content = new QWidget(this);
    auto *contentLayout = new QVBoxLayout(content);
    contentLayout->setContentsMargins(24, 18, 24, 14);
    contentLayout->setSpacing(14);

    m_errorLabel = new QLabel(content);
    m_errorLabel->setObjectName(QStringLiteral("launcherError"));
    m_errorLabel->setWordWrap(true);
    m_errorLabel->setTextInteractionFlags(Qt::TextSelectableByMouse);
    m_errorLabel->hide();
    contentLayout->addWidget(m_errorLabel);

    auto *body = new QHBoxLayout();
    body->setContentsMargins(0, 0, 0, 0);
    body->setSpacing(22);

    auto *left = new QWidget(content);
    left->setObjectName(QStringLiteral("launcherActions"));
    left->setFixedWidth(232);
    auto *leftLayout = new QVBoxLayout(left);
    leftLayout->setContentsMargins(0, 0, 0, 0);
    leftLayout->setSpacing(8);

    auto *startLabel = new QLabel(QStringLiteral("START"), left);
    startLabel->setObjectName(QStringLiteral("launcherSection"));
    leftLayout->addWidget(startLabel);

    auto makeAction = [&](const QString &objectName, const QString &text, const QString &iconName,
                          const QString &tip, const QColor &fixedColor = QColor()) {
        auto *button = new QPushButton(text, left);
        button->setObjectName(objectName);
        button->setProperty("launcherAction", true);
        Icons::setButtonIcon(button, iconName, 17, true, fixedColor);
        button->setToolTip(tip);
        button->setAccessibleName(text);
        button->setAccessibleDescription(tip);
        button->setMinimumHeight(38);
        leftLayout->addWidget(button);
        return button;
    };

    auto *btnNew = makeAction(QStringLiteral("launcherNewProject"), QStringLiteral("New Project"),
                              QStringLiteral("folder-plus"),
                              QStringLiteral("Create a new session from a template (Ctrl+N)"),
                              Theme::onAccentColor());
    auto *btnOpenProject = makeAction(QStringLiteral("launcherOpenProject"), QStringLiteral("Open Project"),
                                      QStringLiteral("folder-open"),
                                      QStringLiteral("Create a session from a .kdenlive project and open it (Ctrl+O)"));
    auto *btnOpenSession = makeAction(QStringLiteral("launcherOpenSession"), QStringLiteral("Open Session"),
                                      QStringLiteral("folder-clock"),
                                      QStringLiteral("Open an existing wide.video session folder (Ctrl+Shift+O)"));
    auto *btnRestoreArchive = makeAction(QStringLiteral("launcherRestoreArchive"), QStringLiteral("Restore Archive"),
                                         QStringLiteral("archive-restore"),
                                         QStringLiteral("Restore a portable .widearchive as a new session copy (Ctrl+Shift+R)"));
    btnNew->setShortcut(QKeySequence(QStringLiteral("Ctrl+N")));
    btnOpenProject->setShortcut(QKeySequence(QStringLiteral("Ctrl+O")));
    btnOpenSession->setShortcut(QKeySequence(QStringLiteral("Ctrl+Shift+O")));
    btnRestoreArchive->setShortcut(QKeySequence(QStringLiteral("Ctrl+Shift+R")));
    connect(btnNew, &QPushButton::clicked, this, &LauncherWindow::chooseNewProject);
    connect(btnOpenProject, &QPushButton::clicked, this, &LauncherWindow::chooseOpenProject);
    connect(btnOpenSession, &QPushButton::clicked, this, &LauncherWindow::chooseOpenSession);
    connect(btnRestoreArchive, &QPushButton::clicked, this, &LauncherWindow::chooseRestoreArchive);

    leftLayout->addStretch(1);

    auto *right = new QVBoxLayout();
    right->setContentsMargins(0, 0, 0, 0);
    right->setSpacing(8);
    auto *recentLabel = new QLabel(QStringLiteral("Recent"), content);
    recentLabel->setObjectName(QStringLiteral("launcherSection"));
    right->addWidget(recentLabel);

    m_recentsScroll = new QScrollArea(content);
    m_recentsScroll->setObjectName(QStringLiteral("launcherRecents"));
    m_recentsScroll->setWidgetResizable(true);
    m_recentsScroll->setFrameShape(QFrame::NoFrame);
    m_recentsScroll->setHorizontalScrollBarPolicy(Qt::ScrollBarAlwaysOff);
    m_recentsScroll->setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Expanding);
    m_recentsScroll->viewport()->setAutoFillBackground(false);
    m_recentsHost = new QWidget(m_recentsScroll);
    m_recentsHost->setObjectName(QStringLiteral("launcherRecentsHost"));
    m_recentsHost->setAutoFillBackground(false);
    m_recentsLayout = new QVBoxLayout(m_recentsHost);
    m_recentsLayout->setContentsMargins(0, 0, 4, 0);
    m_recentsLayout->setSpacing(8);
    m_recentsScroll->setWidget(m_recentsHost);
    right->addWidget(m_recentsScroll, 1);

    body->addWidget(left, 0);
    body->addLayout(right, 1);
    contentLayout->addLayout(body, 1);

    auto *footer = new QHBoxLayout();
    footer->setContentsMargins(0, 0, 0, 0);
    footer->addStretch(1);
    auto *version = new QLabel(QStringLiteral("wide.video 0.2.0"), content);
    version->setObjectName(QStringLiteral("launcherMeta"));
    footer->addWidget(version, 0);
    contentLayout->addLayout(footer);

    root->addWidget(content, 1);

    setTabOrder(btnNew, btnOpenProject);
    setTabOrder(btnOpenProject, btnOpenSession);
    setTabOrder(btnOpenSession, btnRestoreArchive);
    setTabOrder(btnRestoreArchive, btnSettings);
}

bool LauncherWindow::nativeEvent(const QByteArray &eventType, void *message, qintptr *result) {
#ifdef Q_OS_WIN
    // Frameless launcher still resizes from its outer few pixels, matching the
    // editor's border hit-testing.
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
    return QWidget::nativeEvent(eventType, message, result);
}

void LauncherWindow::showError(const QString &message) {
    if (!m_errorLabel) {
        return;
    }
    m_errorLabel->setText(message.trimmed().isEmpty() ? QStringLiteral("Something went wrong.") : message.trimmed());
    m_errorLabel->setVisible(true);
}

void LauncherWindow::clearError() {
    if (!m_errorLabel) {
        return;
    }
    m_errorLabel->clear();
    m_errorLabel->setVisible(false);
}

void LauncherWindow::updateSkipCheckbox() {
    // The startup toggle now lives in the Settings dialog (settingsSkip).
}

void LauncherWindow::reloadRecents() {
    refreshRecents();
}

void LauncherWindow::rebuildReopenMenu() {
    if (!m_reopenMenu) {
        return;
    }
    m_reopenMenu->clear();
    const QList<RecentProject> recents = Launcher::loadRecents();
    int shown = 0;
    for (const RecentProject &recent : recents) {
        QString label = recent.name.trimmed();
        if (label.isEmpty()) {
            label = QFileInfo(recent.sessionDir).fileName();
        }
        QAction *action = m_reopenMenu->addAction(label);
        action->setToolTip(QDir::toNativeSeparators(recent.sessionDir));
        connect(action, &QAction::triggered, this, [this, recent] { openRecent(recent); });
        if (++shown >= kMaxRecents) {
            break;
        }
    }
    if (shown == 0) {
        QAction *empty = m_reopenMenu->addAction(QStringLiteral("No recent projects"));
        empty->setEnabled(false);
    }
}

void LauncherWindow::refreshRecents() {
    if (!m_recentsLayout) {
        return;
    }
    rebuildReopenMenu();
    while (QLayoutItem *item = m_recentsLayout->takeAt(0)) {
        if (QWidget *widget = item->widget()) {
            delete widget;
        }
        delete item;
    }
    const QList<RecentProject> recents = Launcher::loadRecents();
    if (recents.isEmpty()) {
        auto *empty = new QLabel(
            QStringLiteral("No recent projects yet\n\nCreate a new project or open an existing .kdenlive project, session folder or .widearchive to get started."),
            m_recentsHost);
        empty->setObjectName(QStringLiteral("launcherEmpty"));
        empty->setAlignment(Qt::AlignCenter);
        empty->setWordWrap(true);
        m_recentsLayout->addWidget(empty, 1);
        return;
    }
    for (const RecentProject &recent : recents) {
        const bool missing = !Launcher::recentExists(recent);
        const bool recovery = Launcher::recentNeedsRecovery(recent);
        auto *row = new RecentRow(m_recentsHost);
        row->setObjectName(QStringLiteral("launcherRow"));
        row->setProperty("missing", missing);
        row->setToolTip(QDir::toNativeSeparators(recent.sessionDir));
        if (!missing) {
            row->setCursor(Qt::PointingHandCursor);
        }
        auto *rowLayout = new QHBoxLayout(row);
        rowLayout->setContentsMargins(12, 10, 10, 10);
        rowLayout->setSpacing(10);

        auto *iconLabel = new QLabel(row);
        iconLabel->setObjectName(QStringLiteral("launcherRowIcon"));
        iconLabel->setPixmap(Icons::icon(kindIconName(recent.kind)).pixmap(20, 20));
        iconLabel->setFixedSize(24, 24);
        iconLabel->setAlignment(Qt::AlignCenter);
        rowLayout->addWidget(iconLabel, 0, Qt::AlignTop);

        auto *textColumn = new QVBoxLayout();
        textColumn->setContentsMargins(0, 0, 0, 0);
        textColumn->setSpacing(3);
        auto *nameLabel = new QLabel(recent.name, row);
        nameLabel->setObjectName(QStringLiteral("launcherRowName"));
        nameLabel->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Preferred);
        nameLabel->setToolTip(recent.name);
        textColumn->addWidget(nameLabel);
        auto *pathLabel = new QLabel(QDir::toNativeSeparators(recent.sessionDir), row);
        pathLabel->setObjectName(QStringLiteral("launcherRowPath"));
        pathLabel->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Preferred);
        pathLabel->setToolTip(QDir::toNativeSeparators(recent.sessionDir));
        textColumn->addWidget(pathLabel);

        auto *badges = new QHBoxLayout();
        badges->setContentsMargins(0, 1, 0, 0);
        badges->setSpacing(5);
        auto *kindBadge = new QLabel(kindLabel(recent.kind), row);
        kindBadge->setObjectName(QStringLiteral("launcherBadge"));
        badges->addWidget(kindBadge, 0, Qt::AlignLeft);
        if (recovery && !missing) {
            auto *recoveryBadge = new QLabel(QStringLiteral("Recovery available"), row);
            recoveryBadge->setObjectName(QStringLiteral("launcherBadgeWarn"));
            recoveryBadge->setToolTip(QStringLiteral("Backups or a newer journal exist for this session; the editor will offer recovery when it opens."));
            badges->addWidget(recoveryBadge, 0, Qt::AlignLeft);
        }
        if (missing) {
            auto *missingBadge = new QLabel(QStringLiteral("Missing"), row);
            missingBadge->setObjectName(QStringLiteral("launcherBadgeMissing"));
            missingBadge->setToolTip(QStringLiteral("This session folder no longer exists. Remove the entry to tidy the list."));
            badges->addWidget(missingBadge, 0, Qt::AlignLeft);
        }
        badges->addStretch(1);
        textColumn->addLayout(badges);
        rowLayout->addLayout(textColumn, 1);

        auto *openButton = new QPushButton(QStringLiteral("Open"), row);
        openButton->setObjectName(QStringLiteral("launcherOpenRecent"));
        openButton->setProperty("launcherRecentButton", true);
        Icons::setButtonIcon(openButton, QStringLiteral("folder-open"), 14, true);
        openButton->setToolTip(missing
                                   ? QStringLiteral("Session folder is missing")
                                   : QStringLiteral("Open this session in the editor"));
        openButton->setAccessibleName(QStringLiteral("Open %1").arg(recent.name));
        openButton->setEnabled(!missing);
        connect(openButton, &QPushButton::clicked, this, [this, recent] { openRecent(recent); });
        rowLayout->addWidget(openButton, 0, Qt::AlignVCenter);

        auto *folderButton = new QPushButton(row);
        folderButton->setObjectName(QStringLiteral("launcherFolderRecent"));
        folderButton->setProperty("launcherRecentButton", true);
        Icons::setButtonIcon(folderButton, QStringLiteral("folder"), 15, false);
        folderButton->setToolTip(QStringLiteral("Show this session folder in File Explorer"));
        folderButton->setAccessibleName(QStringLiteral("Open folder for %1").arg(recent.name));
        folderButton->setEnabled(!missing);
        connect(folderButton, &QPushButton::clicked, this, [this, recent] {
            if (!Launcher::recentExists(recent)) {
                showError(QStringLiteral("Folder no longer exists: %1")
                              .arg(QDir::toNativeSeparators(recent.sessionDir)));
                return;
            }
            QDesktopServices::openUrl(QUrl::fromLocalFile(recent.sessionDir));
        });
        rowLayout->addWidget(folderButton, 0, Qt::AlignVCenter);

        auto *removeButton = new QPushButton(row);
        removeButton->setObjectName(QStringLiteral("launcherRemoveRecent"));
        removeButton->setProperty("launcherRecentButton", true);
        Icons::setButtonIcon(removeButton, QStringLiteral("trash-2"), 15, false);
        removeButton->setToolTip(QStringLiteral("Remove from recent projects (does not delete any files)"));
        removeButton->setAccessibleName(QStringLiteral("Remove %1 from recent projects").arg(recent.name));
        const QString removeDir = recent.sessionDir;
        connect(removeButton, &QPushButton::clicked, this, [this, removeDir] {
            QTimer::singleShot(0, this, [this, removeDir] {
                Launcher::removeRecent(removeDir);
                reloadRecents();
            });
        });
        rowLayout->addWidget(removeButton, 0, Qt::AlignVCenter);

        row->onActivate = [this, recent, missing] {
            if (missing) {
                showError(QStringLiteral("Session folder is missing: %1")
                              .arg(QDir::toNativeSeparators(recent.sessionDir)));
                return;
            }
            openRecent(recent);
        };
        m_recentsLayout->addWidget(row);
    }
    m_recentsLayout->addStretch(1);
}

void LauncherWindow::openRecent(const RecentProject &recent) {
    if (!Launcher::recentExists(recent)) {
        showError(QStringLiteral("Session folder is missing: %1")
                      .arg(QDir::toNativeSeparators(recent.sessionDir)));
        return;
    }
    clearError();
    m_request = LauncherRequest();
    m_request.kind = LauncherRequest::Kind::OpenSession;
    m_request.path = recent.sessionDir;
    m_request.projectName = recent.name;
    emit openRequested();
}

void LauncherWindow::chooseNewProject() {
    clearError();
    NewProjectDialog dialog(this, Launcher::defaultProjectDir(), Launcher::defaultTemplateId());
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    m_request = dialog.request();
    if (!m_smokeMode) {
        QSettings settings;
        settings.setValue(QStringLiteral("launcher/defaultDir"), m_request.baseDir);
        const LauncherProfile chosen{m_request.aspectRatio, m_request.width,
                                     m_request.height, m_request.fpsNum};
        settings.setValue(QStringLiteral("launcher/defaultTemplate"),
                          Launcher::templateIdForProfile(chosen));
        settings.setValue(QStringLiteral("launcher/defaultAspect"), chosen.aspectRatio);
        settings.setValue(QStringLiteral("launcher/defaultWidth"), chosen.width);
        settings.setValue(QStringLiteral("launcher/defaultHeight"), chosen.height);
        settings.setValue(QStringLiteral("launcher/defaultFps"), chosen.fps);
    }
    emit openRequested();
}

void LauncherWindow::chooseOpenProject() {
    clearError();
    const QString startDir = QSettings().value(QStringLiteral("launcher/lastDir"),
                                               Launcher::defaultProjectDir()).toString();
    const QString path = QFileDialog::getOpenFileName(
        this, QStringLiteral("Open Project"), startDir,
        QStringLiteral("Kdenlive projects (*.kdenlive);;All files (*)"));
    if (path.isEmpty()) {
        return;
    }
    m_request = LauncherRequest();
    m_request.kind = LauncherRequest::Kind::OpenProject;
    m_request.path = absoluteCleanPath(path);
    m_request.projectName = QFileInfo(path).completeBaseName();
    if (!m_smokeMode) {
        QSettings().setValue(QStringLiteral("launcher/lastDir"), QFileInfo(path).absolutePath());
    }
    emit openRequested();
}

void LauncherWindow::chooseOpenSession() {
    clearError();
    const QString startDir = QSettings().value(QStringLiteral("launcher/lastSessionParent"),
                                               Launcher::appSessionsRoot()).toString();
    const QString picked = QFileDialog::getExistingDirectory(
        this, QStringLiteral("Open Session Folder"), startDir);
    if (picked.isEmpty()) {
        return;
    }
    const QString dir = absoluteCleanPath(picked);
    if (!QFileInfo::exists(QDir(dir).filePath(QStringLiteral("session.json")))) {
        showError(QStringLiteral("That folder is not an wide.video session (session.json was not found)."));
        return;
    }
    m_request = LauncherRequest();
    m_request.kind = LauncherRequest::Kind::OpenSession;
    m_request.path = dir;
    m_request.projectName = sessionDisplayName(dir);
    if (!m_smokeMode) {
        QSettings().setValue(QStringLiteral("launcher/lastSessionParent"), QFileInfo(dir).absolutePath());
    }
    emit openRequested();
}

void LauncherWindow::chooseRestoreArchive() {
    clearError();
    const QString startDir = QSettings().value(QStringLiteral("launcher/lastDir"),
                                               Launcher::defaultProjectDir()).toString();
    const QString path = QFileDialog::getOpenFileName(
        this, QStringLiteral("Restore Project Archive"), startDir,
        QStringLiteral("wide.video archives (*.widearchive);;All files (*)"));
    if (path.isEmpty()) {
        return;
    }
    m_request = LauncherRequest();
    m_request.kind = LauncherRequest::Kind::RestoreArchive;
    m_request.path = absoluteCleanPath(path);
    const QString baseName = QFileInfo(path).completeBaseName();
    m_request.projectName = baseName.isEmpty() ? QStringLiteral("Restored archive") : baseName;
    if (!m_smokeMode) {
        QSettings().setValue(QStringLiteral("launcher/lastDir"), QFileInfo(path).absolutePath());
    }
    emit openRequested();
}

void LauncherWindow::dragEnterEvent(QDragEnterEvent *event) {
    if (!event->mimeData() || !event->mimeData()->hasUrls()) {
        return;
    }
    for (const QUrl &url : event->mimeData()->urls()) {
        if (!url.isLocalFile()) {
            continue;
        }
        const QFileInfo info(url.toLocalFile());
        const QString suffix = info.suffix().toLower();
        if (info.isDir() || suffix == QLatin1String("kdenlive")
            || suffix == QLatin1String("widearchive")) {
            event->acceptProposedAction();
            return;
        }
    }
}

void LauncherWindow::dropEvent(QDropEvent *event) {
    if (event->mimeData() && handleDroppedUrls(event->mimeData()->urls())) {
        event->acceptProposedAction();
    }
}

bool LauncherWindow::handleDroppedUrls(const QList<QUrl> &urls) {
    clearError();
    for (const QUrl &url : urls) {
        if (!url.isLocalFile()) {
            continue;
        }
        const QString path = absoluteCleanPath(url.toLocalFile());
        const QFileInfo info(path);
        if (info.isFile()) {
            const QString suffix = info.suffix().toLower();
            if (suffix == QLatin1String("kdenlive")) {
                m_request = LauncherRequest();
                m_request.kind = LauncherRequest::Kind::OpenProject;
                m_request.path = path;
                m_request.projectName = info.completeBaseName();
                emit openRequested();
                return true;
            }
            if (suffix == QLatin1String("widearchive")) {
                m_request = LauncherRequest();
                m_request.kind = LauncherRequest::Kind::RestoreArchive;
                m_request.path = path;
                m_request.projectName = info.completeBaseName().isEmpty()
                    ? QStringLiteral("Restored archive")
                    : info.completeBaseName();
                emit openRequested();
                return true;
            }
        } else if (info.isDir()) {
            if (QFileInfo::exists(QDir(path).filePath(QStringLiteral("session.json")))) {
                m_request = LauncherRequest();
                m_request.kind = LauncherRequest::Kind::OpenSession;
                m_request.path = path;
                m_request.projectName = sessionDisplayName(path);
                emit openRequested();
                return true;
            }
            const QDir dir(path);
            const QStringList projects = dir.entryList({QStringLiteral("*.kdenlive")},
                                                       QDir::Files, QDir::Name);
            if (!projects.isEmpty()) {
                const QString project = absoluteCleanPath(dir.filePath(projects.first()));
                m_request = LauncherRequest();
                m_request.kind = LauncherRequest::Kind::OpenProject;
                m_request.path = project;
                m_request.projectName = QFileInfo(project).completeBaseName();
                emit openRequested();
                return true;
            }
        }
    }
    showError(QStringLiteral("Drop a .kdenlive project, an wide.video session folder or a .widearchive file."));
    return false;
}

void LauncherWindow::chooseSettings() {
    clearError();
    SettingsDialog dialog(m_widevideoPath, QJsonObject(), false, this);
    if (dialog.exec() != QDialog::Accepted) {
        return;
    }
    m_widevideoPath = dialog.widevideoPath();
    updateSkipCheckbox();
    emit settingsChanged();
}

void LauncherWindow::runSmoke(const QString &screenshotPath) {
    QTextStream out(stdout);
    QSettings settings;

    const bool originalRecentsPresent = settings.contains(QStringLiteral("launcher/recents"));
    const QVariant originalRecents = settings.value(QStringLiteral("launcher/recents"));

    const QString tempRoot = QDir(QDir::tempPath()).filePath(
        QStringLiteral("widevideo-launcher-smoke-%1").arg(QDateTime::currentMSecsSinceEpoch()));
    const QString validDir = QDir(tempRoot).filePath(QStringLiteral("demo-session"));
    const QString missingDir = QDir(tempRoot).filePath(QStringLiteral("gone-session"));
    QDir().mkpath(validDir + QStringLiteral("/backups"));
    QFile meta(QDir(validDir).filePath(QStringLiteral("session.json")));
    if (meta.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
        meta.write("{\"name\":\"Demo Session\"}\n");
        meta.close();
    }
    QFile backup(QDir(validDir).filePath(QStringLiteral("backups/working.backup-0001.kdenlive")));
    if (backup.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
        backup.write("<mlt/>\n");
        backup.close();
    }

    const qint64 now = QDateTime::currentSecsSinceEpoch();
    QList<RecentProject> sample;
    RecentProject valid;
    valid.name = QStringLiteral("Demo Session");
    valid.sessionDir = validDir;
    valid.kind = QStringLiteral("session");
    valid.lastOpened = now;
    sample.append(valid);
    RecentProject missing;
    missing.name = QStringLiteral("Gone Project");
    missing.sessionDir = missingDir;
    missing.kind = QStringLiteral("project");
    missing.lastOpened = now - 120;
    sample.append(missing);

    Launcher::saveRecents(sample);
    const QList<RecentProject> loaded = Launcher::loadRecents();
    const bool roundtrip = loaded.size() == 2
        && samePath(loaded.at(0).sessionDir, validDir)
        && loaded.at(0).name == QStringLiteral("Demo Session")
        && samePath(loaded.at(1).sessionDir, missingDir)
        && loaded.at(1).kind == QStringLiteral("project");
    const bool missingDetected = !Launcher::recentExists(loaded.value(1)) && Launcher::recentExists(loaded.value(0));
    const bool recoveryDetected = Launcher::recentNeedsRecovery(loaded.value(0))
        && !Launcher::recentNeedsRecovery(loaded.value(1));

    // Cap and dedupe: eleven entries collapse to ten, and adding an existing
    // directory moves it to the front instead of duplicating it.
    QList<RecentProject> many;
    for (int i = 0; i < 11; ++i) {
        RecentProject entry = valid;
        entry.name = QStringLiteral("Project %1").arg(i);
        entry.sessionDir = QDir(tempRoot).filePath(QStringLiteral("session-%1").arg(i));
        many.append(entry);
    }
    Launcher::saveRecents(many);
    Launcher::addRecent(QStringLiteral("Project 5 moved"), many.at(5).sessionDir, QStringLiteral("session"));
    const QList<RecentProject> capped = Launcher::loadRecents();
    const bool capOk = capped.size() == 10
        && capped.at(0).name == QStringLiteral("Project 5 moved")
        && samePath(capped.at(0).sessionDir, many.at(5).sessionDir)
        && !samePath(capped.at(1).sessionDir, many.at(5).sessionDir);

    Launcher::saveRecents(sample);
    setSmokeMode(true);
    setWidevideoPath(m_widevideoPath);
    reloadRecents();
    if (auto *app = qobject_cast<QApplication *>(QCoreApplication::instance())) {
        app->processEvents();
    }

    const QString newProjectIcon = Icons::icon(QStringLiteral("play")).pixmap(24, 24).isNull()
        ? QString() : QStringLiteral("ok");
    const QIcon fixedIcon = Icons::icon(QStringLiteral("check"), Theme::onAccentColor());
    const bool iconsOk = Icons::count() >= 60 && Icons::has(QStringLiteral("play"))
        && Icons::has(QStringLiteral("clapperboard")) && Icons::has(QStringLiteral("settings"))
        && Icons::has(QStringLiteral("trash-2")) && newProjectIcon == QStringLiteral("ok")
        && !fixedIcon.pixmap(16, 16).isNull();

    const auto *btnNew = findChild<QPushButton *>(QStringLiteral("launcherNewProject"));
    const auto *btnOpenProject = findChild<QPushButton *>(QStringLiteral("launcherOpenProject"));
    const auto *btnOpenSession = findChild<QPushButton *>(QStringLiteral("launcherOpenSession"));
    const auto *btnRestore = findChild<QPushButton *>(QStringLiteral("launcherRestoreArchive"));
    const auto *btnSettings = findChild<QPushButton *>(QStringLiteral("launcherSettings"));
    const bool skipCheckOnLauncher = findChild<QCheckBox *>(QStringLiteral("launcherSkip")) != nullptr;
    const bool actionsOk = btnNew && btnOpenProject && btnOpenSession && btnRestore && btnSettings
        && !btnNew->accessibleName().isEmpty() && !btnOpenProject->accessibleName().isEmpty()
        && !btnNew->icon().isNull() && !btnOpenProject->icon().isNull()
        && !btnOpenSession->icon().isNull() && !btnRestore->icon().isNull()
        && !btnSettings->icon().isNull() && !btnSettings->accessibleName().isEmpty()
        && btnSettings->text().isEmpty() && btnSettings->property("iconOnly").toBool()
        && !skipCheckOnLauncher
        && findChild<QLabel *>(QStringLiteral("launcherSubtitle")) == nullptr;

    // Footer copy: only the version on the right, no executable path and no
    // "Shell" word; no leftover launcher-defaults subtitle either.
    const QList<QLabel *> metaLabels = findChildren<QLabel *>(QStringLiteral("launcherMeta"));
    bool staleLauncherCopy = false;
    for (const QLabel *label : findChildren<QLabel *>()) {
        if (label->text().contains(QStringLiteral("widevideo:"))
            || label->text().contains(QStringLiteral("wide.video Shell"))
            || label->text().contains(QStringLiteral("Launcher defaults"))) {
            staleLauncherCopy = true;
        }
    }
    const bool launcherCopyOk = metaLabels.size() == 1
        && metaLabels.first()->text() == QStringLiteral("wide.video 0.2.0")
        && !staleLauncherCopy;

    const QList<QFrame *> rows = findChildren<QFrame *>(QStringLiteral("launcherRow"));
    const QList<QPushButton *> openRecentButtons = findChildren<QPushButton *>(QStringLiteral("launcherOpenRecent"));
    const QList<QPushButton *> folderRecentButtons = findChildren<QPushButton *>(QStringLiteral("launcherFolderRecent"));
    int enabledOpen = 0;
    for (const QPushButton *button : openRecentButtons) {
        if (button->isEnabled()) {
            ++enabledOpen;
        }
    }
    int enabledFolder = 0;
    for (const QPushButton *button : folderRecentButtons) {
        if (button->isEnabled()) {
            ++enabledFolder;
        }
    }
    bool missingRowSeen = false;
    bool recoveryRowSeen = false;
    for (const QFrame *row : rows) {
        if (row->property("missing").toBool()) {
            missingRowSeen = true;
        }
    }
    if (findChild<QLabel *>(QStringLiteral("launcherBadgeWarn"))) {
        recoveryRowSeen = true;
    }
    const bool recentsUiOk = rows.size() == 2 && openRecentButtons.size() == 2
        && folderRecentButtons.size() == 2 && enabledOpen == 1 && enabledFolder == 1
        && missingRowSeen && recoveryRowSeen
        && findChild<QLabel *>(QStringLiteral("launcherBadgeMissing")) != nullptr;
    auto *reopenButton = findChild<QToolButton *>(QStringLiteral("launcherReopenRecent"));
    auto *reopenMenu = findChild<QMenu *>(QStringLiteral("launcherReopenMenu"));
    bool reopenMenuOk = reopenButton && reopenMenu && reopenButton->menu() == reopenMenu
        && reopenButton->popupMode() == QToolButton::InstantPopup
        && reopenMenu->actions().size() == 2
        && reopenMenu->actions().at(0)->text() == QStringLiteral("Demo Session")
        && reopenMenu->actions().at(0)->toolTip() == QDir::toNativeSeparators(validDir)
        && reopenMenu->actions().at(1)->text() == QStringLiteral("Gone Project");
    if (reopenMenuOk) {
        Launcher::saveRecents(QList<RecentProject>());
        reopenMenu->aboutToShow();
        reopenMenuOk = reopenMenu->actions().size() == 1
            && reopenMenu->actions().first()->text() == QStringLiteral("No recent projects")
            && !reopenMenu->actions().first()->isEnabled();
        Launcher::saveRecents(sample);
        reopenMenu->aboutToShow();
        reopenMenuOk = reopenMenuOk && reopenMenu->actions().size() == 2;
    }

    // New Project dialog: aspect ratio drives the resolution list, frame rate
    // is its own dropdown, and the accepted request carries the explicit
    // profile. There is only the window title, no duplicated inner heading.
    // Seed with a fixed built-in 16:9 template so the checks do not depend on
    // the user's saved default template setting.
    NewProjectDialog newDialog(this, tempRoot, QStringLiteral("hd-1080p25"));
    auto *nameEdit = newDialog.findChild<QLineEdit *>(QStringLiteral("projectName"));
    auto *folderEdit = newDialog.findChild<QLineEdit *>(QStringLiteral("projectFolder"));
    auto *aspectCombo = newDialog.findChild<QComboBox *>(QStringLiteral("projectAspect"));
    auto *resolutionCombo = newDialog.findChild<QComboBox *>(QStringLiteral("projectResolution"));
    auto *fpsCombo = newDialog.findChild<QComboBox *>(QStringLiteral("projectFps"));
    const int defaultResolutionCount = resolutionCombo ? resolutionCombo->count() : 0;
    bool aspectLinkedOk = false;
    if (aspectCombo && resolutionCombo && resolutionCombo->count() > 0) {
        const int portraitIndex = aspectCombo->findText(QStringLiteral("9:16"));
        if (portraitIndex >= 0) {
            aspectCombo->setCurrentIndex(portraitIndex);
            aspectLinkedOk = resolutionCombo->count() == 4
                && resolutionCombo->currentData(Qt::UserRole).toInt() == 1080
                && resolutionCombo->currentData(Qt::UserRole + 1).toInt() == 1920
                && resolutionCombo->itemText(resolutionCombo->count() - 1) == QStringLiteral("Custom...");
        }
    }
    const bool newDialogPopulated = nameEdit && folderEdit && aspectCombo && resolutionCombo && fpsCombo
        && aspectCombo->count() == 5 && defaultResolutionCount == 5 && fpsCombo->count() == 6
        && fpsCombo->itemText(fpsCombo->count() - 1) == QStringLiteral("Custom...")
        && aspectLinkedOk
        && newDialog.findChild<QLabel *>(QStringLiteral("launcherDialogTitle")) == nullptr
        && !nameEdit->text().trimmed().isEmpty()
        && !folderEdit->text().trimmed().isEmpty();
    bool newDialogRejects = false;
    bool newDialogAccepts = false;
    if (nameEdit && folderEdit && aspectCombo && resolutionCombo && fpsCombo
        && resolutionCombo->count() > 0) {
        nameEdit->clear();
        newDialog.accept();
        newDialogRejects = newDialog.result() != QDialog::Accepted;
        nameEdit->setText(QStringLiteral("Smoke Project"));
        folderEdit->setText(tempRoot);
        // 9:16 is selected above; pick 1080 x 1920 and 30 fps.
        if (resolutionCombo->count() > 1) {
            resolutionCombo->setCurrentIndex(1);
        }
        const int fpsIndex = fpsCombo->findData(30);
        if (fpsIndex >= 0) {
            fpsCombo->setCurrentIndex(fpsIndex);
        }
        newDialog.accept();
        const LauncherRequest request = newDialog.request();
        newDialogAccepts = newDialog.result() == QDialog::Accepted
            && request.kind == LauncherRequest::Kind::NewFromTemplate
            && request.projectName == QStringLiteral("Smoke Project")
            && absoluteCleanPath(request.baseDir) == absoluteCleanPath(tempRoot)
            && request.aspectRatio == QStringLiteral("9:16")
            && request.aspectNum == 9 && request.aspectDen == 16
            && request.width == 1080 && request.height == 1920
            && request.fpsNum == 30 && request.fpsDen == 1;
    }

    // Custom resolution and fractional frame rate: Custom... reveals the
    // width/height and num/den spin boxes, and the accepted request carries
    // the explicit values and derived aspect ratio.
    bool newDialogCustomOk = false;
    {
        NewProjectDialog customDialog(this, tempRoot, QStringLiteral("hd-1080p25"));
        auto *cName = customDialog.findChild<QLineEdit *>(QStringLiteral("projectName"));
        auto *cFolder = customDialog.findChild<QLineEdit *>(QStringLiteral("projectFolder"));
        auto *cResolution = customDialog.findChild<QComboBox *>(QStringLiteral("projectResolution"));
        auto *cFps = customDialog.findChild<QComboBox *>(QStringLiteral("projectFps"));
        auto *cAspect = customDialog.findChild<QComboBox *>(QStringLiteral("projectAspect"));
        auto *cWidth = customDialog.findChild<QSpinBox *>(QStringLiteral("projectWidth"));
        auto *cHeight = customDialog.findChild<QSpinBox *>(QStringLiteral("projectHeight"));
        auto *cFpsNum = customDialog.findChild<QSpinBox *>(QStringLiteral("projectFpsNum"));
        auto *cFpsDen = customDialog.findChild<QSpinBox *>(QStringLiteral("projectFpsDen"));
        if (cName && cFolder && cResolution && cFps && cAspect && cWidth && cHeight && cFpsNum && cFpsDen) {
            const bool hiddenBefore = !cWidth->isVisibleTo(&customDialog)
                && !cHeight->isVisibleTo(&customDialog)
                && !cFpsNum->isVisibleTo(&customDialog) && !cFpsDen->isVisibleTo(&customDialog);
            const int resCustom = cResolution->findText(QStringLiteral("Custom..."));
            const int fpsCustom = cFps->findText(QStringLiteral("Custom..."));
            if (resCustom >= 0 && fpsCustom >= 0) {
                cResolution->setCurrentIndex(resCustom);
                cFps->setCurrentIndex(fpsCustom);
            }
            const bool shownAfter = cWidth->isVisibleTo(&customDialog)
                && cHeight->isVisibleTo(&customDialog)
                && cFpsNum->isVisibleTo(&customDialog) && cFpsDen->isVisibleTo(&customDialog);
            cWidth->setValue(1000);
            cHeight->setValue(1000);
            cFpsNum->setValue(24000);
            cFpsDen->setValue(1001);
            const bool aspectFollowed = cAspect->currentText() == QStringLiteral("1:1");
            cName->setText(QStringLiteral("Custom Profile Project"));
            cFolder->setText(tempRoot);
            customDialog.accept();
            const LauncherRequest request = customDialog.request();
            newDialogCustomOk = hiddenBefore && shownAfter && aspectFollowed
                && customDialog.result() == QDialog::Accepted
                && request.aspectRatio == QStringLiteral("1:1")
                && request.aspectNum == 1 && request.aspectDen == 1
                && request.width == 1000 && request.height == 1000
                && request.fpsNum == 24000 && request.fpsDen == 1001
                && request.templateId == QStringLiteral("launcher-1000x1000-24000x1001")
                && request.templateLabel == QStringLiteral("1000x1000 24000/1001 fps");
        }
    }

    SettingsDialog settingsDialog(m_widevideoPath, QJsonObject(), false, this);
    auto *themeCombo = settingsDialog.findChild<QComboBox *>(QStringLiteral("settingsTheme"));
    auto *defaultAspect = settingsDialog.findChild<QComboBox *>(QStringLiteral("settingsDefaultAspect"));
    auto *defaultResolution = settingsDialog.findChild<QComboBox *>(QStringLiteral("settingsDefaultResolution"));
    auto *defaultFps = settingsDialog.findChild<QComboBox *>(QStringLiteral("settingsDefaultFps"));
    auto *exeEdit = settingsDialog.findChild<QLineEdit *>(QStringLiteral("settingsWidevideo"));
    auto *skipSetting = settingsDialog.findChild<QCheckBox *>(QStringLiteral("settingsSkip"));
    auto *openLastSetting = settingsDialog.findChild<QCheckBox *>(QStringLiteral("settingsOpenLast"));
    auto *generalButton = settingsDialog.findChild<QPushButton *>(QStringLiteral("settingsCategoryGeneral"));
    auto *projectButton = settingsDialog.findChild<QPushButton *>(QStringLiteral("settingsCategoryProject"));
    auto *appearanceButton = settingsDialog.findChild<QPushButton *>(QStringLiteral("settingsCategoryAppearance"));
    auto *pages = settingsDialog.findChild<QStackedWidget *>(QStringLiteral("settingsPages"));
    const bool settingsCategoriesOk = generalButton && projectButton && appearanceButton && pages
        && pages->count() == 3
        && settingsDialog.findChild<QFrame *>(QStringLiteral("settingsCategoryDivider")) != nullptr
        && settingsDialog.findChild<QFrame *>(QStringLiteral("settingsFooterDivider")) != nullptr
        && settingsDialog.findChild<QComboBox *>(QStringLiteral("settingsProjectPreset")) == nullptr
        && generalButton->isChecked() && pages->currentIndex() == 0;
    bool categorySwitchOk = false;
    if (settingsCategoriesOk) {
        projectButton->click();
        categorySwitchOk = pages->currentIndex() == 1 && projectButton->isChecked()
            && !generalButton->isChecked();
        appearanceButton->click();
        categorySwitchOk = categorySwitchOk && pages->currentIndex() == 2
            && appearanceButton->isChecked();
        generalButton->click();
        categorySwitchOk = categorySwitchOk && pages->currentIndex() == 0
            && generalButton->isChecked();
    }
    bool defaultProfileLinked = false;
    if (defaultAspect && defaultResolution && defaultResolution->count() > 0) {
        const int portraitIndex = defaultAspect->findText(QStringLiteral("9:16"));
        if (portraitIndex >= 0) {
            defaultAspect->setCurrentIndex(portraitIndex);
            defaultProfileLinked = defaultResolution->count() == 4
                && defaultResolution->currentData(Qt::UserRole).toInt() == 1080
                && defaultResolution->currentData(Qt::UserRole + 1).toInt() == 1920;
        }
    }
    bool staleSettingsCopy = false;
    for (const QLabel *label : settingsDialog.findChildren<QLabel *>()) {
        if (label->text().contains(QStringLiteral("Launcher defaults"))) {
            staleSettingsCopy = true;
        }
    }
    const bool settingsCopyOk = !staleSettingsCopy;
    const bool settingsDialogOk = themeCombo && themeCombo->count() == 3
        && defaultAspect && defaultAspect->count() == 5
        && defaultResolution && defaultFps && defaultFps->count() == 6
        && settingsDialog.findChild<QSpinBox *>(QStringLiteral("settingsDefaultWidth")) != nullptr
        && settingsDialog.findChild<QSpinBox *>(QStringLiteral("settingsDefaultHeight")) != nullptr
        && settingsDialog.findChild<QSpinBox *>(QStringLiteral("settingsDefaultFpsNum")) != nullptr
        && settingsDialog.findChild<QSpinBox *>(QStringLiteral("settingsDefaultFpsDen")) != nullptr
        && defaultProfileLinked
        && settingsDialog.findChild<QComboBox *>(QStringLiteral("settingsDefaultTemplate")) == nullptr
        && exeEdit && !exeEdit->text().trimmed().isEmpty() && skipSetting
        && settingsCategoriesOk && categorySwitchOk && settingsCopyOk;

    // The "Open Last Project on Launch" toggle is present and its helper
    // follows the saved key; restore the real preference afterwards.
    bool openLastToggleOk = openLastSetting
        && openLastSetting->text() == QStringLiteral("Open Last Project on Launch");
    {
        const bool hadKey = settings.contains(QStringLiteral("launcher/openLast"));
        const QVariant previous = settings.value(QStringLiteral("launcher/openLast"));
        settings.setValue(QStringLiteral("launcher/openLast"), true);
        settings.sync();
        openLastToggleOk = openLastToggleOk && Launcher::defaultOpenLast();
        settings.setValue(QStringLiteral("launcher/openLast"), false);
        settings.sync();
        openLastToggleOk = openLastToggleOk && !Launcher::defaultOpenLast();
        if (hadKey) {
            settings.setValue(QStringLiteral("launcher/openLast"), previous);
        } else {
            settings.remove(QStringLiteral("launcher/openLast"));
        }
        settings.sync();
    }

    // Dropping a .kdenlive project, an .widearchive or a session folder fills a
    // launcher request; an unrelated file shows the inline error instead.
    bool dropOk = false;
    {
        const QString dropProject = QDir(tempRoot).filePath(QStringLiteral("drop-project.kdenlive"));
        QFile projectFile(dropProject);
        if (projectFile.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
            projectFile.write("<mlt/>\n");
            projectFile.close();
        }
        const QString dropArchive = QDir(tempRoot).filePath(QStringLiteral("drop-project.widearchive"));
        QFile archiveFile(dropArchive);
        if (archiveFile.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
            archiveFile.write("WIDEARCHIVE\n");
            archiveFile.close();
        }
        const QString dropFolder = QDir(tempRoot).filePath(QStringLiteral("drop-folder"));
        QDir().mkpath(dropFolder);
        QFile::copy(dropProject, QDir(dropFolder).filePath(QStringLiteral("nested.kdenlive")));
        const QString badFile = QDir(tempRoot).filePath(QStringLiteral("drop-notes.txt"));
        QFile notesFile(badFile);
        if (notesFile.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
            notesFile.write("not a project\n");
            notesFile.close();
        }

        LauncherWindow dropWindow;
        dropWindow.setSmokeMode(true);
        dropWindow.setWidevideoPath(m_widevideoPath);
        int openSignals = 0;
        QObject::connect(&dropWindow, &LauncherWindow::openRequested, &dropWindow,
                         [&openSignals] { ++openSignals; });
        const auto dropped = [&dropWindow](const QString &path) {
            return dropWindow.handleDroppedUrls({QUrl::fromLocalFile(path)});
        };

        const bool projectDropOk = dropped(dropProject) && openSignals == 1
            && dropWindow.pendingRequest().kind == LauncherRequest::Kind::OpenProject
            && samePath(dropWindow.pendingRequest().path, dropProject);
        const bool sessionDropOk = dropped(validDir) && openSignals == 2
            && dropWindow.pendingRequest().kind == LauncherRequest::Kind::OpenSession
            && samePath(dropWindow.pendingRequest().path, validDir);
        const bool archiveDropOk = dropped(dropArchive) && openSignals == 3
            && dropWindow.pendingRequest().kind == LauncherRequest::Kind::RestoreArchive
            && samePath(dropWindow.pendingRequest().path, dropArchive);
        const bool folderDropOk = dropped(dropFolder) && openSignals == 4
            && dropWindow.pendingRequest().kind == LauncherRequest::Kind::OpenProject
            && dropWindow.pendingRequest().path.endsWith(QStringLiteral("nested.kdenlive"),
                                                         Qt::CaseInsensitive);
        const bool badDropRejected = !dropped(badFile) && openSignals == 4;
        const auto *errorLabel = dropWindow.findChild<QLabel *>(QStringLiteral("launcherError"));
        const bool badDropErrorOk = errorLabel && !errorLabel->text().trimmed().isEmpty();
        dropOk = projectDropOk && sessionDropOk && archiveDropOk && folderDropOk
            && badDropRejected && badDropErrorOk;
    }

    bool settingsScreenshotOk = false;
    bool dialogChromeOk = false;
    if (settingsCategoriesOk) {
        const QString settingsPng = QFileInfo(screenshotPath).dir().filePath(
            QStringLiteral("settings-smoke.png"));
        if (QFileInfo::exists(settingsPng)) {
            QFile::remove(settingsPng);
        }
        projectButton->click();
        settingsDialog.show();
        QApplication::processEvents();
        auto *settingsBar = settingsDialog.findChild<QWidget *>(QStringLiteral("dialogTitleBar"));
        const bool settingsChrome = settingsBar && settingsBar->isVisible()
            && settingsBar->geometry() == QRect(0, 0, settingsDialog.width(), 38)
            && settingsDialog.layout()
            && settingsDialog.layout()->contentsMargins().top() >= 38
            && settingsDialog.windowTitle() == QStringLiteral("wide.video")
            && settingsDialog.windowFlags().testFlag(Qt::FramelessWindowHint);
        auto *newBar = newDialog.findChild<QWidget *>(QStringLiteral("dialogTitleBar"));
        const bool newChrome = newBar != nullptr
            && newDialog.windowTitle() == QStringLiteral("New Project")
            && newDialog.windowFlags().testFlag(Qt::FramelessWindowHint)
            && windowFlags().testFlag(Qt::FramelessWindowHint)
            && findChild<QWidget *>(QStringLiteral("windowTitleBar")) != nullptr;
        dialogChromeOk = settingsChrome && newChrome;
        const QPixmap settingsShot = settingsDialog.grab();
        settingsDialog.hide();
        settingsScreenshotOk = !settingsShot.isNull() && settingsShot.save(settingsPng)
            && QFileInfo::exists(settingsPng) && QFileInfo(settingsPng).size() > 0;
    }

    // Settings-level checks that do not mutate the user's real preferences:
    // template list and name/path helpers.
    bool templatesOk = Launcher::templates().size() == 6;
    for (const LauncherTemplate &tpl : Launcher::templates()) {
        templatesOk = templatesOk && !tpl.id.isEmpty() && !tpl.label.isEmpty() && !tpl.description.isEmpty();
    }
    const QString sanitized = Launcher::sanitizeName(QStringLiteral("  My: Project / Cut?  "));
    const bool sanitizeOk = !sanitized.isEmpty() && !sanitized.contains(QLatin1Char(':'))
        && !sanitized.contains(QLatin1Char('/')) && !sanitized.contains(QLatin1Char('?'))
        && !sanitized.contains(QLatin1Char(' ')) && Launcher::sanitizeName(QStringLiteral("CON"))
            .compare(QStringLiteral("CON-project"), Qt::CaseInsensitive) == 0
        && Launcher::sanitizeName(QStringLiteral("   ")) == QStringLiteral("project");
    const QString uniqueBase = QDir(tempRoot).filePath(QStringLiteral("unique-check"));
    const QString uniqueOne = Launcher::uniqueDir(uniqueBase, QStringLiteral("cut"));
    QDir().mkpath(uniqueOne);
    const QString uniqueTwo = Launcher::uniqueDir(uniqueBase, QStringLiteral("cut"));
    const bool uniqueOk = uniqueOne != uniqueTwo && QFileInfo(uniqueTwo).fileName() == QStringLiteral("cut-2");

    // Real host round-trip: turn each launcher request kind into a session via
    // the same prepareSession() path main.cpp uses. Everything created here is
    // under the smoke temp tree or is our own unique app-data session folder,
    // and is removed again below.
    bool prepareNewOk = false;
    bool prepareProjectOk = false;
    bool prepareSessionOk = false;
    bool prepareArchiveOk = false;
    bool prepareErrorsOk = false;
    bool prepareCustomOk = false;
    bool prepareNtscOk = false;
    QString createdSessionDir;
    QString customSessionDir;
    QString ntscSessionDir;
    QString projectSessionDir;
    QString restoredSessionDir;
    {
        LauncherRequest newRequest;
        newRequest.kind = LauncherRequest::Kind::NewFromTemplate;
        newRequest.templateId = Launcher::templates().at(5).id;
        newRequest.projectName = QStringLiteral("Launcher Smoke Project");
        newRequest.baseDir = QDir(tempRoot).filePath(QStringLiteral("projects"));
        QString preparedDir;
        QString preparedName;
        QString preparedKind;
        QString prepareError;
        prepareNewOk = Launcher::prepareSession(newRequest, m_widevideoPath, &preparedDir,
                                                &preparedName, &preparedKind, &prepareError);
        createdSessionDir = preparedDir;
        prepareNewOk = prepareNewOk && QFileInfo(createdSessionDir).isDir()
            && QFileInfo::exists(QDir(createdSessionDir).filePath(QStringLiteral("session.json")))
            && QFileInfo(createdSessionDir).fileName().startsWith(QStringLiteral("Launcher-Smoke-Project-"))
            && preparedName == QStringLiteral("Launcher Smoke Project")
            && preparedKind == QStringLiteral("template");
        // Explicit profile from the New Project dropdowns: synthesize a
        // template JSON and create the session through --template-file.
        LauncherRequest customRequest;
        customRequest.kind = LauncherRequest::Kind::NewFromTemplate;
        customRequest.templateId = QStringLiteral("launcher-1080x1920-30");
        customRequest.templateLabel = QStringLiteral("1080x1920 30 fps");
        customRequest.projectName = QStringLiteral("Launcher Custom Profile");
        customRequest.baseDir = QDir(tempRoot).filePath(QStringLiteral("projects"));
        customRequest.aspectRatio = QStringLiteral("9:16");
        customRequest.aspectNum = 9;
        customRequest.aspectDen = 16;
        customRequest.width = 1080;
        customRequest.height = 1920;
        customRequest.fpsNum = 30;
        customRequest.fpsDen = 1;
        QString customDir;
        QString customName;
        QString customKind;
        QString customError;
        prepareCustomOk = Launcher::prepareSession(customRequest, m_widevideoPath, &customDir,
                                                   &customName, &customKind, &customError);
        customSessionDir = customDir;
        if (prepareCustomOk) {
            const QString projectFile = QDir(customSessionDir).filePath(QStringLiteral("working.kdenlive"));
            QFile projectSource(projectFile);
            QString xml;
            if (projectSource.open(QIODevice::ReadOnly)) {
                xml = QString::fromUtf8(projectSource.readAll());
            }
            prepareCustomOk = QFileInfo(customSessionDir).isDir()
                && QFileInfo::exists(QDir(customSessionDir).filePath(QStringLiteral("session.json")))
                && customKind == QStringLiteral("template")
                && xml.contains(QStringLiteral("width=\"1080\""))
                && xml.contains(QStringLiteral("height=\"1920\""))
                && xml.contains(QStringLiteral("frame_rate_num=\"30\""))
                && xml.contains(QStringLiteral("display_aspect_num=\"9\""));
        }
        // Fractional frame rate and a non-preset resolution: 29.97 fps at
        // 1920x1200, verified in the generated project XML.
        LauncherRequest ntscRequest;
        ntscRequest.kind = LauncherRequest::Kind::NewFromTemplate;
        ntscRequest.templateId = QStringLiteral("launcher-1920x1200-30000x1001");
        ntscRequest.templateLabel = QStringLiteral("1920x1200 30000/1001 fps");
        ntscRequest.projectName = QStringLiteral("Launcher NTSC Profile");
        ntscRequest.baseDir = QDir(tempRoot).filePath(QStringLiteral("projects"));
        ntscRequest.aspectRatio = QStringLiteral("8:5");
        ntscRequest.aspectNum = 8;
        ntscRequest.aspectDen = 5;
        ntscRequest.width = 1920;
        ntscRequest.height = 1200;
        ntscRequest.fpsNum = 30000;
        ntscRequest.fpsDen = 1001;
        QString ntscDirOut;
        QString ntscNameOut;
        QString ntscKindOut;
        QString ntscError;
        prepareNtscOk = Launcher::prepareSession(ntscRequest, m_widevideoPath, &ntscDirOut,
                                                 &ntscNameOut, &ntscKindOut, &ntscError);
        ntscSessionDir = ntscDirOut;
        if (prepareNtscOk) {
            const QString projectFile = QDir(ntscSessionDir).filePath(QStringLiteral("working.kdenlive"));
            QFile projectSource(projectFile);
            QString xml;
            if (projectSource.open(QIODevice::ReadOnly)) {
                xml = QString::fromUtf8(projectSource.readAll());
            }
            prepareNtscOk = QFileInfo(ntscSessionDir).isDir()
                && QFileInfo::exists(QDir(ntscSessionDir).filePath(QStringLiteral("session.json")))
                && ntscKindOut == QStringLiteral("template")
                && xml.contains(QStringLiteral("width=\"1920\""))
                && xml.contains(QStringLiteral("height=\"1200\""))
                && xml.contains(QStringLiteral("frame_rate_num=\"30000\""))
                && xml.contains(QStringLiteral("frame_rate_den=\"1001\""))
                && xml.contains(QStringLiteral("display_aspect_num=\"8\""))
                && xml.contains(QStringLiteral("display_aspect_den=\"5\""));
        }
        if (prepareNewOk) {
            const QString projectFile = QDir(createdSessionDir).filePath(QStringLiteral("working.kdenlive"));
            LauncherRequest projectRequest;
            projectRequest.kind = LauncherRequest::Kind::OpenProject;
            projectRequest.path = projectFile;
            projectRequest.projectName = QStringLiteral("Launcher Smoke Project");
            QString projectDir;
            QString projectName;
            QString projectKind;
            QString projectError;
            prepareProjectOk = Launcher::prepareSession(projectRequest, m_widevideoPath, &projectDir,
                                                        &projectName, &projectKind, &projectError);
            projectSessionDir = projectDir;
            prepareProjectOk = prepareProjectOk && QFileInfo(projectDir).isDir()
                && QFileInfo::exists(QDir(projectDir).filePath(QStringLiteral("session.json")))
                && projectName == QStringLiteral("Launcher Smoke Project")
                && projectKind == QStringLiteral("project");

            LauncherRequest sessionRequest;
            sessionRequest.kind = LauncherRequest::Kind::OpenSession;
            sessionRequest.path = createdSessionDir;
            QString sessionDirOut;
            QString sessionNameOut;
            QString sessionKindOut;
            QString sessionError;
            prepareSessionOk = Launcher::prepareSession(sessionRequest, m_widevideoPath, &sessionDirOut,
                                                        &sessionNameOut, &sessionKindOut, &sessionError)
                && absoluteCleanPath(sessionDirOut) == absoluteCleanPath(createdSessionDir)
                && !sessionNameOut.trimmed().isEmpty()
                && sessionNameOut == QFileInfo(createdSessionDir).fileName()
                && sessionKindOut == QStringLiteral("session");

            const QString archiveFile = QDir(tempRoot).filePath(QStringLiteral("launcher-smoke.widearchive"));
            QProcess archiveProcess;
            ProcessUtil::hideChildWindow(archiveProcess);
            archiveProcess.start(m_widevideoPath,
                                 {QStringLiteral("session"), QStringLiteral("archive"), createdSessionDir,
                                  QStringLiteral("--out"), archiveFile, QStringLiteral("--json")});
            if (archiveProcess.waitForFinished(60000)
                && archiveProcess.exitStatus() == QProcess::NormalExit
                && archiveProcess.exitCode() == 0 && QFileInfo::exists(archiveFile)) {
                LauncherRequest archiveRequest;
                archiveRequest.kind = LauncherRequest::Kind::RestoreArchive;
                archiveRequest.path = archiveFile;
                archiveRequest.projectName = QStringLiteral("Launcher Smoke Restored");
                QString restoredDir;
                QString restoredName;
                QString restoredKind;
                QString archiveError;
                prepareArchiveOk = Launcher::prepareSession(archiveRequest, m_widevideoPath, &restoredDir,
                                                            &restoredName, &restoredKind, &archiveError);
                restoredSessionDir = restoredDir;
                prepareArchiveOk = prepareArchiveOk && QFileInfo(restoredDir).isDir()
                    && QFileInfo::exists(QDir(restoredDir).filePath(QStringLiteral("session.json")))
                    && restoredName == QStringLiteral("Launcher Smoke Restored")
                    && restoredKind == QStringLiteral("archive");
            }
        }
        // Failure paths surface an error instead of emitting a request.
        LauncherRequest missingSession;
        missingSession.kind = LauncherRequest::Kind::OpenSession;
        missingSession.path = missingDir;
        QString errorOne;
        const bool missingRejected = !Launcher::prepareSession(missingSession, m_widevideoPath, nullptr,
                                                               nullptr, nullptr, &errorOne)
            && !errorOne.trimmed().isEmpty();
        LauncherRequest missingProject;
        missingProject.kind = LauncherRequest::Kind::OpenProject;
        missingProject.path = QDir(tempRoot).filePath(QStringLiteral("no-such.kdenlive"));
        QString errorTwo;
        const bool projectRejected = !Launcher::prepareSession(missingProject, m_widevideoPath, nullptr,
                                                               nullptr, nullptr, &errorTwo)
            && !errorTwo.trimmed().isEmpty();
        LauncherRequest unknownTemplate = newRequest;
        unknownTemplate.templateId = QStringLiteral("not-a-template");
        QString errorThree;
        const bool templateRejected = !Launcher::prepareSession(unknownTemplate, m_widevideoPath, nullptr,
                                                                nullptr, nullptr, &errorThree)
            && !errorThree.trimmed().isEmpty();
        prepareErrorsOk = missingRejected && projectRejected && templateRejected;
    }

    const QPixmap shot = grab();
    const bool saved = !shot.isNull() && shot.save(screenshotPath);
    const bool screenshotOk = saved && QFileInfo::exists(screenshotPath) && QFileInfo(screenshotPath).size() > 0;

    // Restore the real recents list and clean up the temporary tree before
    // leaving, whatever the outcome.
    if (originalRecentsPresent) {
        settings.setValue(QStringLiteral("launcher/recents"), originalRecents);
    } else {
        settings.remove(QStringLiteral("launcher/recents"));
    }
    settings.sync();
    QDir(tempRoot).removeRecursively();
    for (const QString &dir : {createdSessionDir, customSessionDir, ntscSessionDir}) {
        if (!dir.isEmpty()) {
            QDir(dir).removeRecursively();
        }
    }
    if (!projectSessionDir.isEmpty()) {
        QDir(projectSessionDir).removeRecursively();
    }
    if (!restoredSessionDir.isEmpty()) {
        QDir(restoredSessionDir).removeRecursively();
    }

    const bool ok = iconsOk && actionsOk && launcherCopyOk && settingsCopyOk
        && recentsUiOk && reopenMenuOk && roundtrip && missingDetected
        && recoveryDetected && capOk && newDialogPopulated && newDialogRejects && newDialogAccepts
        && newDialogCustomOk
        && settingsDialogOk && openLastToggleOk && dropOk
        && settingsScreenshotOk && dialogChromeOk && templatesOk && sanitizeOk && uniqueOk
        && prepareNewOk && prepareCustomOk && prepareNtscOk && prepareProjectOk && prepareSessionOk && prepareArchiveOk
        && prepareErrorsOk && screenshotOk;
    out << "LAUNCHER_OK"
        << " icons_count=" << Icons::count()
        << " icon_registry=" << (iconsOk ? 1 : 0)
        << " actions=" << (actionsOk ? 1 : 0)
        << " launcher_copy=" << (launcherCopyOk ? 1 : 0)
        << " settings_copy=" << (settingsCopyOk ? 1 : 0)
        << " recents_ui=" << (recentsUiOk ? 1 : 0)
        << " launcher_reopen_menu=" << (reopenMenuOk ? 1 : 0)
        << " recent_rows=" << rows.size()
        << " recent_roundtrip=" << (roundtrip ? 1 : 0)
        << " recent_missing=" << (missingDetected ? 1 : 0)
        << " recent_recovery=" << (recoveryDetected ? 1 : 0)
        << " recents_cap=" << (capOk ? 1 : 0)
        << " templates=" << Launcher::templates().size()
        << " new_dialog=" << (newDialogPopulated && newDialogAccepts ? 1 : 0)
        << " new_dialog_rejects=" << (newDialogRejects ? 1 : 0)
        << " new_dialog_custom=" << (newDialogCustomOk ? 1 : 0)
        << " settings_dialog=" << (settingsDialogOk ? 1 : 0)
        << " settings_categories=" << ((settingsCategoriesOk && categorySwitchOk) ? 1 : 0)
        << " open_last_toggle=" << (openLastToggleOk ? 1 : 0)
        << " launcher_drop=" << (dropOk ? 1 : 0)
        << " settings_screenshot=" << (settingsScreenshotOk ? 1 : 0)
        << " dialog_chrome=" << (dialogChromeOk ? 1 : 0)
        << " sanitize=" << (sanitizeOk ? 1 : 0)
        << " unique_dir=" << (uniqueOk ? 1 : 0)
        << " prepare_new=" << (prepareNewOk ? 1 : 0)
        << " prepare_custom=" << (prepareCustomOk ? 1 : 0)
        << " prepare_ntsc=" << (prepareNtscOk ? 1 : 0)
        << " prepare_project=" << (prepareProjectOk ? 1 : 0)
        << " prepare_session=" << (prepareSessionOk ? 1 : 0)
        << " prepare_archive=" << (prepareArchiveOk ? 1 : 0)
        << " prepare_errors=" << (prepareErrorsOk ? 1 : 0)
        << " screenshot=" << (screenshotOk ? screenshotPath : QStringLiteral("FAILED"))
        << "\n";
    QApplication::exit(ok ? 0 : 4);
}

int Launcher::runSmoke(const QString &screenshotPath, const QString &widevideoExe) {
    LauncherWindow window;
    window.setSmokeMode(true);
    window.setWidevideoPath(widevideoExe);
    window.show();
    QTimer::singleShot(250, &window, [&window, screenshotPath] { window.runSmoke(screenshotPath); });
    return QApplication::exec();
}
