#include "dialogs.h"

#include "icons.h"
#include "launcher.h"
#include "library.h"
#include "theme.h"

#include <cmath>

#include <QAbstractItemView>
#include <QApplication>
#include <QButtonGroup>
#include <QCheckBox>
#include <QColor>
#include <QColorDialog>
#include <QComboBox>
#include <QCoreApplication>
#include <QDialogButtonBox>
#include <QDir>
#include <QDoubleSpinBox>
#include <QFileDialog>
#include <QFileInfo>
#include <QFormLayout>
#include <QFrame>
#include <QHBoxLayout>
#include <QJsonValue>
#include <QKeySequenceEdit>
#include <QLabel>
#include <QLayout>
#include <QLineEdit>
#include <QMessageBox>
#include <QMouseEvent>
#include <QPlainTextEdit>
#include <QProgressBar>
#include <QScrollArea>
#include <QSet>
#include <QSettings>
#include <QSignalBlocker>
#include <QPushButton>
#include <QSpinBox>
#include <QStackedWidget>
#include <QStandardPaths>
#include <QStorageInfo>
#include <QVBoxLayout>

namespace {

QString formatByteSize(qint64 bytes) {
    const double value = static_cast<double>(bytes);
    constexpr double kKiB = 1024.0;
    constexpr double kMiB = kKiB * 1024.0;
    constexpr double kGiB = kMiB * 1024.0;
    if (value >= kGiB) {
        return QStringLiteral("%1 GB").arg(value / kGiB, 0, 'f', 1);
    }
    if (value >= kMiB) {
        return QStringLiteral("%1 MB").arg(value / kMiB, 0, 'f', 1);
    }
    if (value >= kKiB) {
        return QStringLiteral("%1 KB").arg(value / kKiB, 0, 'f', 1);
    }
    return QStringLiteral("%1 bytes").arg(bytes);
}

QJsonValue typedParamValue(const QString &raw) {
    const QString value = raw.trimmed();
    if (value.compare(QStringLiteral("true"), Qt::CaseInsensitive) == 0) {
        return QJsonValue(true);
    }
    if (value.compare(QStringLiteral("false"), Qt::CaseInsensitive) == 0) {
        return QJsonValue(false);
    }
    bool ok = false;
    const double number = value.toDouble(&ok);
    if (ok) {
        return QJsonValue(number);
    }
    return QJsonValue(value);
}

QString formatParamValue(const QJsonValue &value) {
    if (value.isBool()) {
        return value.toBool() ? QStringLiteral("true") : QStringLiteral("false");
    }
    if (value.isDouble()) {
        return QString::number(value.toDouble(), 'g', 12);
    }
    return value.toString();
}

/// Map an MLT/Kdenlive keyframe interpolation separator to the model's
/// snake_case interpolation name (same table as `widevideo_core::Interpolation`).
bool interpolationFromSeparator(QChar ch, QString *name) {
    if (ch == QLatin1Char('|') || ch == QLatin1Char('!')) {
        *name = QStringLiteral("discrete");
        return true;
    }
    static const char kSeps[] = "~$-abcdefghijklmnopqrstuvwxyzABCD";
    static const char *kNames[] = {
        "smooth", "smooth_natural", "smooth_tight",
        "sinusoidal_in", "sinusoidal_out", "sinusoidal_in_out",
        "quadratic_in", "quadratic_out", "quadratic_in_out",
        "cubic_in", "cubic_out", "cubic_in_out",
        "quartic_in", "quartic_out", "quartic_in_out",
        "quintic_in", "quintic_out", "quintic_in_out",
        "exponential_in", "exponential_out", "exponential_in_out",
        "circular_in", "circular_out", "circular_in_out",
        "back_in", "back_out", "back_in_out",
        "elastic_in", "elastic_out", "elastic_in_out",
        "bounce_in", "bounce_out", "bounce_in_out",
    };
    const int index = QLatin1String(kSeps).indexOf(ch);
    if (index < 0 || index >= static_cast<int>(sizeof(kNames) / sizeof(kNames[0]))) {
        return false;
    }
    *name = QString::fromLatin1(kNames[index]);
    return true;
}

QString interpolationSeparator(const QString &name) {
    if (name.isEmpty() || name == QLatin1String("linear")) {
        return QString();
    }
    if (name == QLatin1String("discrete")) {
        return QStringLiteral("!");
    }
    static const char kSeps[] = "~$-abcdefghijklmnopqrstuvwxyzABCD";
    static const char *kNames[] = {
        "smooth", "smooth_natural", "smooth_tight",
        "sinusoidal_in", "sinusoidal_out", "sinusoidal_in_out",
        "quadratic_in", "quadratic_out", "quadratic_in_out",
        "cubic_in", "cubic_out", "cubic_in_out",
        "quartic_in", "quartic_out", "quartic_in_out",
        "quintic_in", "quintic_out", "quintic_in_out",
        "exponential_in", "exponential_out", "exponential_in_out",
        "circular_in", "circular_out", "circular_in_out",
        "back_in", "back_out", "back_in_out",
        "elastic_in", "elastic_out", "elastic_in_out",
        "bounce_in", "bounce_out", "bounce_in_out",
    };
    for (size_t i = 0; i < sizeof(kNames) / sizeof(kNames[0]); ++i) {
        if (name == QLatin1String(kNames[i])) {
            return QString(QChar(QLatin1Char(kSeps[i])));
        }
    }
    return QString();
}

/// Parse `frame[marker]=value` entries separated by `;` or newlines into the
/// model's JSON keyframe list. Returns an error message on malformed input.
QString parseKeyframesText(const QString &text, QJsonArray *out) {
    *out = QJsonArray();
    QString normalized = text;
    normalized.replace(QLatin1Char('\n'), QLatin1Char(';'));
    const QStringList parts = normalized.split(QLatin1Char(';'));
    bool havePrevious = false;
    qint64 previousFrame = 0;
    for (const QString &rawPart : parts) {
        const QString part = rawPart.trimmed();
        if (part.isEmpty()) {
            continue;
        }
        const int eq = part.indexOf(QLatin1Char('='));
        if (eq < 0) {
            return QStringLiteral("keyframe '%1' has no '='").arg(part);
        }
        QString left = part.left(eq).trimmed();
        QString interpolation = QStringLiteral("linear");
        if (!left.isEmpty()) {
            const QChar last = left.at(left.size() - 1);
            if (!last.isDigit() && !last.isSpace()) {
                QString name;
                if (interpolationFromSeparator(last, &name)) {
                    interpolation = name;
                    left.chop(1);
                    left = left.trimmed();
                }
            }
        }
        bool frameOk = false;
        const qint64 frame = left.toLongLong(&frameOk);
        if (!frameOk || frame < 0) {
            return QStringLiteral("invalid keyframe frame '%1' (use a non-negative integer frame)").arg(left);
        }
        QString right = part.mid(eq + 1).trimmed();
        if (!right.isEmpty()) {
            const QChar last = right.at(right.size() - 1);
            if (!last.isDigit() && !last.isSpace() && last != QLatin1Char('.')) {
                QString name;
                if (interpolationFromSeparator(last, &name)) {
                    interpolation = name;
                    right.chop(1);
                    right = right.trimmed();
                }
            }
        }
        bool valueOk = false;
        const double value = right.toDouble(&valueOk);
        if (!valueOk || !std::isfinite(value)) {
            return QStringLiteral("invalid keyframe value '%1'").arg(right);
        }
        if (havePrevious && frame <= previousFrame) {
            return QStringLiteral("keyframe frames must be strictly increasing (%1 after %2)")
                .arg(frame).arg(previousFrame);
        }
        havePrevious = true;
        previousFrame = frame;
        out->append(QJsonObject{
            {QStringLiteral("frame"), frame},
            {QStringLiteral("value"), value},
            {QStringLiteral("interpolation"), interpolation},
        });
    }
    return QString();
}

} // namespace

// ---------------------------------------------------------------------------
// MarkerDialog

MarkerDialog::MarkerDialog(const QJsonObject &marker, const QJsonArray &categories,
                           QWidget *parent)
    : FramelessDialog(parent) {
    setWindowTitle(QStringLiteral("Edit Marker"));
    auto *layout = new QVBoxLayout(this);
    auto *form = new QFormLayout();

    const int frame = marker.value(QStringLiteral("frame")).toInt();
    form->addRow(QStringLiteral("Frame"), new QLabel(QString::number(frame), this));

    m_text = new QLineEdit(marker.value(QStringLiteral("text")).toString(), this);
    m_text->setPlaceholderText(QStringLiteral("Marker text"));
    form->addRow(QStringLiteral("Text"), m_text);

    m_category = new QComboBox(this);
    for (const QJsonValue &value : categories) {
        const QJsonObject category = value.toObject();
        const QString name = category.value(QStringLiteral("name")).toString();
        if (name.isEmpty()) {
            continue;
        }
        m_category->addItem(name);
        m_category->setItemData(m_category->count() - 1,
                                category.value(QStringLiteral("color")).toString(), Qt::UserRole + 1);
    }
    if (m_category->count() == 0) {
        m_category->addItem(QStringLiteral("Category 1"));
    }
    const QString existingCategory = marker.value(QStringLiteral("category")).toString();
    if (!existingCategory.isEmpty()) {
        const int index = m_category->findText(existingCategory);
        if (index >= 0) {
            m_category->setCurrentIndex(index);
        } else {
            m_category->addItem(existingCategory);
            m_category->setCurrentIndex(m_category->count() - 1);
        }
    }
    form->addRow(QStringLiteral("Category"), m_category);

    m_duration = new QSpinBox(this);
    m_duration->setRange(0, 1000000);
    m_duration->setSuffix(QStringLiteral(" frames"));
    m_duration->setSpecialValueText(QStringLiteral("point marker"));
    m_duration->setValue(marker.value(QStringLiteral("duration")).toInt());
    form->addRow(QStringLiteral("Range"), m_duration);
    layout->addLayout(form);

    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, this);
    connect(buttons, &QDialogButtonBox::accepted, this, &QDialog::accept);
    connect(buttons, &QDialogButtonBox::rejected, this, &QDialog::reject);
    layout->addWidget(buttons);
}

QString MarkerDialog::text() const { return m_text->text(); }
QString MarkerDialog::category() const { return m_category->currentText(); }
int MarkerDialog::durationFrames() const { return m_duration->value(); }

void MarkerDialog::setTextValue(const QString &text) { m_text->setText(text); }
void MarkerDialog::setCategory(const QString &category) {
    const int index = m_category->findText(category);
    if (index >= 0) {
        m_category->setCurrentIndex(index);
    } else {
        m_category->addItem(category);
        m_category->setCurrentIndex(m_category->count() - 1);
    }
}
void MarkerDialog::setDurationFrames(int frames) { m_duration->setValue(frames); }

// ---------------------------------------------------------------------------
// TitleDialog

namespace {

bool isHexColor(const QString &text) {
    if (text.size() != 7 || text.at(0) != QLatin1Char('#')) {
        return false;
    }
    for (int i = 1; i < 7; ++i) {
        const QChar ch = text.at(i);
        const bool digit = ch >= QLatin1Char('0') && ch <= QLatin1Char('9');
        const bool lower = ch >= QLatin1Char('a') && ch <= QLatin1Char('f');
        const bool upper = ch >= QLatin1Char('A') && ch <= QLatin1Char('F');
        if (!digit && !lower && !upper) {
            return false;
        }
    }
    return true;
}

} // namespace

TitleDialog::TitleDialog(const QString &text, int fontSize, const QString &color,
                         bool editing, QWidget *parent)
    : FramelessDialog(parent) {
    setWindowTitle(editing ? QStringLiteral("Edit Title") : QStringLiteral("Add Title"));
    auto *layout = new QVBoxLayout(this);
    auto *form = new QFormLayout();

    m_text = new QPlainTextEdit(this);
    m_text->setPlaceholderText(QStringLiteral("Title text (line breaks and Unicode are supported)"));
    m_text->setFixedHeight(84);
    m_text->setPlainText(text);
    form->addRow(QStringLiteral("Text"), m_text);

    m_size = new QSpinBox(this);
    m_size->setRange(4, 512);
    m_size->setSuffix(QStringLiteral(" px"));
    m_size->setValue(qBound(4, fontSize, 512));
    form->addRow(QStringLiteral("Font size"), m_size);

    auto *colorRow = new QWidget(this);
    auto *colorLayout = new QHBoxLayout(colorRow);
    colorLayout->setContentsMargins(0, 0, 0, 0);
    m_color = new QLineEdit(colorRow);
    m_color->setPlaceholderText(QStringLiteral("#rrggbb"));
    m_color->setMaxLength(7);
    m_color->setText(color);
    colorLayout->addWidget(m_color, 1);
    m_swatch = new QLabel(colorRow);
    m_swatch->setFixedSize(24, 24);
    colorLayout->addWidget(m_swatch);
    auto *pick = new QPushButton(QStringLiteral("Pick..."), colorRow);
    colorLayout->addWidget(pick);
    form->addRow(QStringLiteral("Foreground colour"), colorRow);
    layout->addLayout(form);

    auto *hint = new QLabel(
        QStringLiteral("The title is anchored at the playhead as one text item on a transparent background."),
        this);
    hint->setWordWrap(true);
    layout->addWidget(hint);

    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, this);
    connect(buttons, &QDialogButtonBox::accepted, this, [this] {
        if (validate().isEmpty()) {
            accept();
        }
    });
    connect(buttons, &QDialogButtonBox::rejected, this, &QDialog::reject);
    layout->addWidget(buttons);

    connect(m_color, &QLineEdit::textChanged, this, &TitleDialog::updateSwatch);
    connect(pick, &QPushButton::clicked, this, &TitleDialog::pickColor);
    updateSwatch();
}

QString TitleDialog::titleText() const { return m_text->toPlainText(); }
int TitleDialog::fontSize() const { return m_size->value(); }
QString TitleDialog::color() const { return m_color->text().trimmed().toLower(); }

void TitleDialog::setTitleText(const QString &text) { m_text->setPlainText(text); }
void TitleDialog::setFontSize(int size) { m_size->setValue(qBound(4, size, 512)); }
void TitleDialog::setColor(const QString &color) { m_color->setText(color); }

void TitleDialog::updateSwatch() {
    const QString value = m_color->text().trimmed();
    if (isHexColor(value)) {
        m_swatch->setStyleSheet(QStringLiteral("background-color: %1; border: 1px solid #555;").arg(value));
    } else {
        m_swatch->setStyleSheet(QStringLiteral("background-color: transparent; border: 1px dashed #a33;"));
    }
}

void TitleDialog::pickColor() {
    const QColor initial = isHexColor(m_color->text().trimmed())
        ? QColor(m_color->text().trimmed())
        : QColor(Qt::white);
    const QColor chosen = QColorDialog::getColor(initial, this, QStringLiteral("Title Foreground Colour"));
    if (chosen.isValid()) {
        m_color->setText(chosen.name(QColor::HexRgb).toLower());
    }
}

QString TitleDialog::validate() const {
    if (m_text->toPlainText().trimmed().isEmpty()) {
        return QStringLiteral("Title text must not be empty.");
    }
    if (m_text->toPlainText().size() > 2000) {
        return QStringLiteral("Title text is too long (maximum 2000 characters).");
    }
    if (!isHexColor(m_color->text().trimmed())) {
        return QStringLiteral("Foreground colour must be #rrggbb.");
    }
    return QString();
}

// ---------------------------------------------------------------------------
// KeywordsDialog

KeywordsDialog::KeywordsDialog(const QString &sourceLabel, const QStringList &keywords,
                               QWidget *parent)
    : FramelessDialog(parent) {
    setWindowTitle(sourceLabel.isEmpty() ? QStringLiteral("Edit Keywords")
                                         : QStringLiteral("Edit Keywords - %1").arg(sourceLabel));
    auto *layout = new QVBoxLayout(this);
    auto *form = new QFormLayout();
    m_keywords = new QLineEdit(this);
    m_keywords->setPlaceholderText(QStringLiteral("interview, b-roll, night"));
    m_keywords->setClearButtonEnabled(true);
    m_keywords->setText(Library::encodeKeywords(keywords));
    form->addRow(QStringLiteral("Keywords"), m_keywords);
    layout->addLayout(form);

    auto *hint = new QLabel(
        QStringLiteral("Separate keywords with commas. Up to 32 keywords, 40 characters each; "
                       "duplicates are removed (case-insensitive). Clear the field to remove all keywords."),
        this);
    hint->setWordWrap(true);
    layout->addWidget(hint);

    auto *statusRow = new QHBoxLayout();
    m_error = new QLabel(this);
    m_error->setStyleSheet(QStringLiteral("color: #e06c75;"));
    m_error->setWordWrap(true);
    m_count = new QLabel(this);
    statusRow->addWidget(m_error, 1);
    statusRow->addWidget(m_count);
    layout->addLayout(statusRow);

    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, this);
    connect(buttons, &QDialogButtonBox::accepted, this, [this] {
        const QString reason = validate();
        if (reason.isEmpty()) {
            accept();
        } else {
            m_error->setText(reason);
        }
    });
    connect(buttons, &QDialogButtonBox::rejected, this, &QDialog::reject);
    layout->addWidget(buttons);

    auto refresh = [this] {
        m_error->clear();
        m_count->setText(QStringLiteral("%1 / 32").arg(Library::parseKeywords(m_keywords->text()).size()));
    };
    connect(m_keywords, &QLineEdit::textChanged, this, [refresh](const QString &) { refresh(); });
    refresh();
}

QStringList KeywordsDialog::keywords() const {
    return Library::parseKeywords(m_keywords->text());
}

QString KeywordsDialog::keywordsText() const {
    return m_keywords->text();
}

void KeywordsDialog::setKeywords(const QStringList &keywords) {
    m_keywords->setText(Library::encodeKeywords(keywords));
}

void KeywordsDialog::setKeywordsText(const QString &text) {
    m_keywords->setText(text);
}

QString KeywordsDialog::validate() const {
    const QString raw = m_keywords->text();
    if (raw.trimmed().isEmpty()) {
        return QString();
    }
    const QStringList parts = raw.split(QLatin1Char(','));
    for (const QString &part : parts) {
        if (part.trimmed().isEmpty()) {
            return QStringLiteral("Keywords must not be empty (remove extra commas).");
        }
        for (const QChar ch : part) {
            if (ch.category() == QChar::Other_Control) {
                return QStringLiteral("A keyword contains control characters.");
            }
        }
    }
    return Library::normalizeKeywords(parts);
}

// ---------------------------------------------------------------------------
// EffectDialog

namespace {

/// Service and parameters for the EffectDialog preset combo. False for the
/// "custom" entry (and out-of-range indexes).
bool effectPresetDefinition(int index, QString *service, QJsonObject *params) {
    if (index == 0) {
        *service = QStringLiteral("brightness");
        *params = QJsonObject{{QStringLiteral("level"), 1.0}};
        return true;
    }
    if (index == 1) {
        *service = QStringLiteral("volume");
        *params = QJsonObject{{QStringLiteral("gain"), 0.0}};
        return true;
    }
    return false;
}

} // namespace

EffectDialog::EffectDialog(const QString &ownerText, const QJsonObject &existing,
                           bool editing, QWidget *parent)
    : FramelessDialog(parent), m_editing(editing) {
    setWindowTitle(editing ? QStringLiteral("Edit Effect") : QStringLiteral("Add Effect"));
    auto *layout = new QVBoxLayout(this);
    auto *form = new QFormLayout();
    form->addRow(QStringLiteral("Owner"), new QLabel(ownerText, this));

    m_service = new QLineEdit(this);
    m_service->setPlaceholderText(QStringLiteral("MLT service, e.g. brightness"));
    form->addRow(QStringLiteral("Service"), m_service);

    m_preset = new QComboBox(this);
    m_preset->addItem(QStringLiteral("brightness (level)"));
    m_preset->addItem(QStringLiteral("volume (gain)"));
    m_preset->addItem(QStringLiteral("custom"));
    form->addRow(QStringLiteral("Preset"), m_preset);

    m_params = new QPlainTextEdit(this);
    m_params->setPlaceholderText(QStringLiteral("key=value, one per line"));
    m_params->setFixedHeight(110);
    form->addRow(QStringLiteral("Parameters"), m_params);

    m_keyframeParam = new QLineEdit(this);
    m_keyframeParam->setPlaceholderText(QStringLiteral("parameter to animate, e.g. level (blank: no animation)"));
    form->addRow(QStringLiteral("Keyframe parameter"), m_keyframeParam);

    m_keyframes = new QPlainTextEdit(this);
    m_keyframes->setPlaceholderText(QStringLiteral("frame[marker]=value; frame=value\nmarkers: ~ smooth, ! discrete, $ natural (e.g. 0=1.0; 24~=2.5)"));
    m_keyframes->setFixedHeight(80);
    form->addRow(QStringLiteral("Keyframes"), m_keyframes);

    m_disabled = new QCheckBox(QStringLiteral("Disabled (kept in the effect stack, not rendered)"), this);
    form->addRow(QString(), m_disabled);
    layout->addLayout(form);

    auto *hint = new QLabel(
        QStringLiteral("Parameters are typed: numbers, true/false, or text. Keyframes are clip-relative "
                       "frames for clip effects and timeline frames for track effects; the animated "
                       "parameter is stored in the keyframes, not in Parameters."),
        this);
    hint->setWordWrap(true);
    layout->addWidget(hint);

    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, this);
    connect(buttons, &QDialogButtonBox::accepted, this, [this] {
        if (validate().isEmpty()) {
            accept();
        }
    });
    connect(buttons, &QDialogButtonBox::rejected, this, &QDialog::reject);
    layout->addWidget(buttons);

    connect(m_preset, QOverload<int>::of(&QComboBox::currentIndexChanged), this,
            &EffectDialog::applyPreset);
    // Hovering a preset in the open popup previews it on the viewer; leaving
    // the popup (or picking an entry) clears the preview.
    if (m_preset->view() && m_preset->view()->viewport()) {
        m_preset->view()->viewport()->installEventFilter(this);
        m_preset->view()->viewport()->setMouseTracking(true);
    }

    if (editing) {
        m_service->setText(existing.value(QStringLiteral("service")).toString());
        m_service->setReadOnly(true);
        m_preset->setEnabled(false);
        QStringList lines;
        const QJsonObject params = existing.value(QStringLiteral("params")).toObject();
        for (auto it = params.begin(); it != params.end(); ++it) {
            lines.append(QStringLiteral("%1=%2").arg(it.key(), formatParamValue(it.value())));
        }
        m_params->setPlainText(lines.join('\n'));
        m_disabled->setChecked(existing.value(QStringLiteral("disabled")).toBool());
        m_keyframeParam->setText(existing.value(QStringLiteral("keyframe_param")).toString());
        const QJsonArray keyframes = existing.value(QStringLiteral("keyframes")).toArray();
        QStringList entries;
        for (const QJsonValue &value : keyframes) {
            const QJsonObject kf = value.toObject();
            const QString interpolation =
                kf.value(QStringLiteral("interpolation")).toString(QStringLiteral("linear"));
            entries.append(QStringLiteral("%1%2=%3")
                               .arg(kf.value(QStringLiteral("frame")).toInteger())
                               .arg(interpolationSeparator(interpolation),
                                    formatParamValue(kf.value(QStringLiteral("value")))));
        }
        m_keyframes->setPlainText(entries.join(QStringLiteral("; ")));
    } else {
        m_service->setText(QStringLiteral("brightness"));
        m_params->setPlainText(QStringLiteral("level=1.0"));
    }
}

void EffectDialog::applyPreset(int index) {
    if (m_editing || index < 0) {
        return;
    }
    clearPresetHover();
    QString service;
    QJsonObject params;
    if (effectPresetDefinition(index, &service, &params)) {
        m_service->setText(service);
        QStringList lines;
        for (auto it = params.begin(); it != params.end(); ++it) {
            lines.append(QStringLiteral("%1=%2").arg(it.key(), formatParamValue(it.value())));
        }
        m_params->setPlainText(lines.join(QLatin1Char('\n')));
    } else {
        m_service->setFocus();
        m_service->selectAll();
    }
}

bool EffectDialog::eventFilter(QObject *watched, QEvent *event) {
    if (m_preset && m_preset->view() && watched == m_preset->view()->viewport()) {
        if (event->type() == QEvent::MouseMove) {
            auto *mouseEvent = static_cast<QMouseEvent *>(event);
            hoverPreset(m_preset->view()->indexAt(mouseEvent->position().toPoint()).row());
        } else if (event->type() == QEvent::Leave || event->type() == QEvent::Hide) {
            clearPresetHover();
        }
    }
    return FramelessDialog::eventFilter(watched, event);
}

int EffectDialog::presetCount() const { return m_preset ? m_preset->count() : 0; }

void EffectDialog::hoverPreset(int index) {
    if (m_editing) {
        return;
    }
    QString service;
    QJsonObject params;
    if (!effectPresetDefinition(index, &service, &params)) {
        clearPresetHover();
        return;
    }
    if (m_hoverActive && m_previewService == service && m_previewParams == params) {
        return;
    }
    m_hoverActive = true;
    m_previewService = service;
    m_previewParams = params;
    emit presetHovered(service, params);
}

void EffectDialog::clearPresetHover() {
    if (!m_hoverActive) {
        return;
    }
    m_hoverActive = false;
    m_previewService.clear();
    m_previewParams = QJsonObject();
    emit presetHoverCleared();
}

bool EffectDialog::hoverPresetAt(int index) {
    hoverPreset(index);
    return m_hoverActive;
}

void EffectDialog::clearPresetHoverForTest() { clearPresetHover(); }

// ---------------------------------------------------------------------------
// NumericEntryDialog

NumericEntryDialog::NumericEntryDialog(const QString &title, const QString &label, double value,
                                       double minimum, double maximum, double step, int decimals,
                                       QWidget *parent)
    : FramelessDialog(parent) {
    setWindowTitle(title);
    auto *layout = new QVBoxLayout(this);
    if (!label.isEmpty()) {
        auto *hint = new QLabel(label, this);
        hint->setWordWrap(true);
        layout->addWidget(hint);
    }
    m_spin = new QDoubleSpinBox(this);
    m_spin->setObjectName(QStringLiteral("numericEntrySpin"));
    m_spin->setDecimals(qMax(0, decimals));
    m_spin->setRange(minimum, maximum);
    m_spin->setSingleStep(step > 0.0 ? step : 0.01);
    m_spin->setKeyboardTracking(false);
    m_spin->setValue(value);
    m_spin->selectAll();
    layout->addWidget(m_spin);
    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, this);
    connect(buttons, &QDialogButtonBox::accepted, this, &QDialog::accept);
    connect(buttons, &QDialogButtonBox::rejected, this, &QDialog::reject);
    layout->addWidget(buttons);
    setMinimumWidth(280);
}

double NumericEntryDialog::value() const { return m_spin ? m_spin->value() : 0.0; }

void NumericEntryDialog::setValue(double value) {
    if (m_spin) {
        m_spin->setValue(value);
    }
}

// ---------------------------------------------------------------------------
// PasteAttributesDialog

PasteAttributesDialog::PasteAttributesDialog(const QString &sourceLabel,
                                             const QJsonObject &attributes, QWidget *parent)
    : FramelessDialog(parent) {
    setWindowTitle(QStringLiteral("Paste Attributes"));
    auto *layout = new QVBoxLayout(this);
    auto *intro = new QLabel(
        sourceLabel.isEmpty()
            ? QStringLiteral("Choose which attributes to paste onto the selected clip:")
            : QStringLiteral("Copied from %1. Choose which attributes to paste onto the selected clip:")
                  .arg(sourceLabel),
        this);
    intro->setWordWrap(true);
    layout->addWidget(intro);

    struct GroupDef {
        const char *key;
        const char *label;
        const char *missing;
    };
    const GroupDef groups[] = {
        {"effects", "Effects", "no user effects copied"},
        {"grade", "Colour grade (lift / gamma / gain)", "no colour grade copied"},
        {"motion", "Motion (zoom and centre)", "no motion copied"},
        {"lut", "3D LUT", "no LUT copied"},
        {"speed", "Speed", "no speed change copied"},
    };
    for (const GroupDef &group : groups) {
        const QString key = QString::fromLatin1(group.key);
        const QJsonValue value = attributes.value(key);
        bool available = false;
        if (key == QLatin1String("effects")) {
            available = value.isArray() && !value.toArray().isEmpty();
        } else if (key == QLatin1String("lut")) {
            available = value.isString() && !value.toString().trimmed().isEmpty();
        } else if (key == QLatin1String("speed")) {
            available = value.isDouble() && qAbs(value.toDouble(1.0) - 1.0) > 1e-9;
        } else {
            available = value.isObject() && !value.toObject().isEmpty();
        }
        const QString label = QString::fromLatin1(group.label);
        auto *box = new QCheckBox(available ? label
                                            : QStringLiteral("%1 (%2)").arg(label, QString::fromLatin1(group.missing)),
                                  this);
        box->setObjectName(QStringLiteral("pasteAttr_") + key);
        box->setChecked(available);
        box->setEnabled(available);
        if (!available) {
            box->setToolTip(QStringLiteral("The copied clip has %1").arg(QString::fromLatin1(group.missing)));
        } else {
            m_available.append(key);
        }
        m_boxes.insert(key, box);
        m_order.append(key);
        layout->addWidget(box);
        connect(box, &QCheckBox::toggled, this, [this](bool) {
            if (m_error) {
                m_error->clear();
            }
        });
    }

    m_error = new QLabel(this);
    m_error->setObjectName(QStringLiteral("pasteAttributesError"));
    m_error->setStyleSheet(QStringLiteral("color: #ff6b6b;"));
    m_error->setWordWrap(true);
    layout->addWidget(m_error);

    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, this);
    connect(buttons, &QDialogButtonBox::accepted, this, [this] {
        if (validate().isEmpty()) {
            accept();
        }
    });
    connect(buttons, &QDialogButtonBox::rejected, this, &QDialog::reject);
    layout->addWidget(buttons);
    setMinimumWidth(360);
}

QJsonObject PasteAttributesDialog::options() const {
    QJsonObject result;
    for (const QString &key : m_order) {
        QCheckBox *box = m_boxes.value(key);
        if (box && box->isEnabled() && box->isChecked()) {
            result.insert(key, true);
        }
    }
    return result;
}

void PasteAttributesDialog::setOption(const QString &name, bool enabled) {
    QCheckBox *box = m_boxes.value(name);
    if (box && box->isEnabled()) {
        box->setChecked(enabled);
    }
}

bool PasteAttributesDialog::option(const QString &name) const {
    QCheckBox *box = m_boxes.value(name);
    return box && box->isEnabled() && box->isChecked();
}

QString PasteAttributesDialog::validate() const {
    if (options().isEmpty()) {
        const QString message = QStringLiteral("Choose at least one attribute to paste.");
        if (m_error) {
            m_error->setText(message);
        }
        return message;
    }
    if (m_error) {
        m_error->clear();
    }
    return QString();
}

QString EffectDialog::service() const { return m_service->text().trimmed(); }

QJsonObject EffectDialog::params() const {
    QJsonObject result;
    const QStringList lines = m_params->toPlainText().split('\n');
    for (const QString &line : lines) {
        const QString trimmed = line.trimmed();
        if (trimmed.isEmpty()) {
            continue;
        }
        const int eq = trimmed.indexOf('=');
        if (eq <= 0) {
            continue;
        }
        const QString key = trimmed.left(eq).trimmed();
        const QString value = trimmed.mid(eq + 1);
        result.insert(key, typedParamValue(value));
    }
    return result;
}

bool EffectDialog::disabled() const { return m_disabled->isChecked(); }

QString EffectDialog::keyframeParam() const { return m_keyframeParam->text().trimmed(); }

QJsonArray EffectDialog::keyframes() const {
    QJsonArray parsed;
    parseKeyframesText(m_keyframes->toPlainText(), &parsed);
    return parsed;
}

QString EffectDialog::validate() const {
    if (service().isEmpty()) {
        return QStringLiteral("enter an effect service id (for example brightness)");
    }
    const QJsonObject parsedParams = params();
    const QStringList lines = m_params->toPlainText().split('\n');
    for (const QString &line : lines) {
        const QString trimmed = line.trimmed();
        if (trimmed.isEmpty()) {
            continue;
        }
        const int eq = trimmed.indexOf('=');
        if (eq <= 0) {
            return QStringLiteral("parameter line '%1' must be key=value").arg(trimmed);
        }
        if (trimmed.left(eq).trimmed().isEmpty()) {
            return QStringLiteral("parameter line '%1' has an empty key").arg(trimmed);
        }
    }
    const QString param = keyframeParam();
    if (param.isEmpty() && !m_keyframes->toPlainText().trimmed().isEmpty()) {
        return QStringLiteral("enter the keyframe parameter name (e.g. level) for these keyframes");
    }
    QJsonArray parsed;
    const QString kfError = parseKeyframesText(m_keyframes->toPlainText(), &parsed);
    if (!kfError.isEmpty()) {
        return kfError;
    }
    if (!param.isEmpty() && parsed.isEmpty()) {
        return QStringLiteral("enter at least one keyframe for parameter '%1' (or clear the parameter name)")
            .arg(param);
    }
    if (!param.isEmpty() && parsedParams.contains(param)) {
        return QStringLiteral("parameter '%1' is animated: remove it from Parameters (it lives in the keyframes)")
            .arg(param);
    }
    return QString();
}

void EffectDialog::setService(const QString &service) { m_service->setText(service); }
void EffectDialog::setParamsText(const QString &text) { m_params->setPlainText(text); }
void EffectDialog::setKeyframeParamText(const QString &text) { m_keyframeParam->setText(text); }
void EffectDialog::setKeyframesText(const QString &text) { m_keyframes->setPlainText(text); }
void EffectDialog::setDisabled(bool disabled) { m_disabled->setChecked(disabled); }

// ---------------------------------------------------------------------------
// TransitionDialog

namespace {

bool isManagedTransitionParam(const QString &key) {
    static const QStringList managed{
        QStringLiteral("a_track"),
        QStringLiteral("b_track"),
        QStringLiteral("mlt_service"),
        QStringLiteral("disable"),
        QStringLiteral("internal_added"),
        QStringLiteral("widevideo:id"),
    };
    return managed.contains(key);
}

} // namespace

TransitionDialog::TransitionDialog(const QJsonObject &existing, const QJsonArray &tracks,
                                   bool editing, const QString &defaultToTrack, QWidget *parent)
    : FramelessDialog(parent), m_editing(editing) {
    setWindowTitle(editing ? QStringLiteral("Edit Transition") : QStringLiteral("Add Transition"));
    auto *layout = new QVBoxLayout(this);
    auto *form = new QFormLayout();

    m_preset = new QComboBox(this);
    m_preset->addItem(QStringLiteral("luma (dissolve / wipe)"), QStringLiteral("luma"));
    m_preset->addItem(QStringLiteral("mix (audio mix)"), QStringLiteral("mix"));
    m_preset->addItem(QStringLiteral("qtblend (compositing)"), QStringLiteral("qtblend"));
    m_preset->addItem(QStringLiteral("affine (transform)"), QStringLiteral("affine"));
    m_preset->addItem(QStringLiteral("frei0r.cairoblend (compositing)"), QStringLiteral("frei0r.cairoblend"));
    m_preset->addItem(QStringLiteral("custom"), QString());
    form->addRow(QStringLiteral("Preset"), m_preset);

    m_service = new QLineEdit(this);
    m_service->setPlaceholderText(QStringLiteral("MLT transition service, e.g. luma"));
    form->addRow(QStringLiteral("Service"), m_service);

    m_fromTrack = new QComboBox(this);
    m_fromTrack->addItem(QStringLiteral("(background track 0)"), QString());
    m_toTrack = new QComboBox(this);
    for (const QJsonValue &value : tracks) {
        const QJsonObject track = value.toObject();
        const QString id = track.value(QStringLiteral("id")).toString();
        if (id.isEmpty()) {
            continue;
        }
        const QString kind = track.value(QStringLiteral("kind")).toString();
        const QString name = track.value(QStringLiteral("name")).toString();
        const QString label = name.isEmpty() ? QStringLiteral("%1 (%2)").arg(id, kind)
                                             : QStringLiteral("%1 - %2 (%3)").arg(id, name, kind);
        m_fromTrack->addItem(label, id);
        m_toTrack->addItem(label, id);
    }
    form->addRow(QStringLiteral("From track"), m_fromTrack);
    form->addRow(QStringLiteral("To track"), m_toTrack);

    m_params = new QPlainTextEdit(this);
    m_params->setPlaceholderText(QStringLiteral("key=value, one per line"));
    m_params->setFixedHeight(110);
    form->addRow(QStringLiteral("Parameters"), m_params);

    m_disabled = new QCheckBox(QStringLiteral("Disabled (kept on the timeline, not rendered)"), this);
    form->addRow(QString(), m_disabled);
    layout->addLayout(form);

    auto *hint = new QLabel(
        editing ? QStringLiteral("Track binding, service, disable flag and params are updated in place; "
                                 "the transition id stays the same.")
                : QStringLiteral("Parameters are typed: numbers, true/false, or text. The from track "
                                 "may be the background track 0; internal Kdenlive mix/compositing "
                                 "transitions stay untouched."),
        this);
    hint->setWordWrap(true);
    layout->addWidget(hint);

    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, this);
    layout->addWidget(buttons);
    connect(buttons, &QDialogButtonBox::accepted, this, [this] {
        const QString error = validate();
        if (!error.isEmpty()) {
            QMessageBox::warning(this, windowTitle(), error);
            return;
        }
        accept();
    });
    connect(buttons, &QDialogButtonBox::rejected, this, &QDialog::reject);
    connect(m_preset, QOverload<int>::of(&QComboBox::currentIndexChanged), this,
            &TransitionDialog::applyPreset);

    if (editing) {
        m_service->setText(existing.value(QStringLiteral("service")).toString());
        const QString from = existing.value(QStringLiteral("from_track")).toString();
        const int fromIndex = m_fromTrack->findData(from);
        m_fromTrack->setCurrentIndex(fromIndex >= 0 ? fromIndex : 0);
        const int toIndex = m_toTrack->findData(existing.value(QStringLiteral("to_track")).toString());
        m_toTrack->setCurrentIndex(toIndex >= 0 ? toIndex : 0);
        QStringList lines;
        const QJsonObject existingParams = existing.value(QStringLiteral("params")).toObject();
        for (auto it = existingParams.constBegin(); it != existingParams.constEnd(); ++it) {
            lines.append(QStringLiteral("%1=%2").arg(it.key(), formatParamValue(it.value())));
        }
        m_params->setPlainText(lines.join(QLatin1Char('\n')));
        m_disabled->setChecked(existing.value(QStringLiteral("disabled")).toBool());
        m_preset->setCurrentIndex(m_preset->count() - 1);
    } else {
        const int toIndex = m_toTrack->findData(defaultToTrack);
        if (toIndex >= 0) {
            m_toTrack->setCurrentIndex(toIndex);
            // Default the source to the track just below the destination, or
            // the background track when the destination is the bottom track.
            if (m_toTrack->count() > 1 && toIndex > 0) {
                m_fromTrack->setCurrentIndex(toIndex);
            }
        } else if (m_toTrack->count() > 0) {
            m_toTrack->setCurrentIndex(0);
        }
    }
}

void TransitionDialog::applyPreset(int index) {
    if (index < 0) {
        return;
    }
    const QString service = m_preset->itemData(index).toString();
    if (!service.isEmpty()) {
        m_service->setText(service);
    }
}

QString TransitionDialog::service() const { return m_service->text().trimmed(); }

QString TransitionDialog::fromTrack() const { return m_fromTrack->currentData().toString(); }

QString TransitionDialog::toTrack() const { return m_toTrack->currentData().toString(); }

QJsonObject TransitionDialog::params() const {
    QJsonObject parsed;
    const QStringList lines = m_params->toPlainText().split(QLatin1Char('\n'));
    for (const QString &line : lines) {
        const QString trimmed = line.trimmed();
        const int eq = trimmed.indexOf(QLatin1Char('='));
        if (trimmed.isEmpty() || eq <= 0) {
            continue;
        }
        parsed.insert(trimmed.left(eq).trimmed(), typedParamValue(trimmed.mid(eq + 1)));
    }
    return parsed;
}

bool TransitionDialog::disabled() const { return m_disabled->isChecked(); }

void TransitionDialog::setService(const QString &service) { m_service->setText(service); }

void TransitionDialog::setFromTrack(const QString &trackId) {
    const int index = trackId.isEmpty() ? 0 : m_fromTrack->findData(trackId);
    m_fromTrack->setCurrentIndex(index >= 0 ? index : 0);
}

void TransitionDialog::setToTrack(const QString &trackId) {
    const int index = m_toTrack->findData(trackId);
    if (index >= 0) {
        m_toTrack->setCurrentIndex(index);
    }
}

void TransitionDialog::setParamsText(const QString &text) { m_params->setPlainText(text); }

void TransitionDialog::setDisabled(bool disabled) { m_disabled->setChecked(disabled); }

QString TransitionDialog::validate() const {
    const QString svc = service();
    if (svc.isEmpty()) {
        return QStringLiteral("enter a transition service id (for example luma)");
    }
    for (const QChar ch : svc) {
        if (ch.isSpace()) {
            return QStringLiteral("transition service '%1' must not contain spaces").arg(svc);
        }
    }
    if (toTrack().isEmpty()) {
        return QStringLiteral("choose a destination track for the transition");
    }
    QSet<QString> seen;
    const QStringList lines = m_params->toPlainText().split(QLatin1Char('\n'));
    for (const QString &line : lines) {
        const QString trimmed = line.trimmed();
        if (trimmed.isEmpty()) {
            continue;
        }
        const int eq = trimmed.indexOf(QLatin1Char('='));
        if (eq <= 0) {
            return QStringLiteral("parameter line '%1' must be key=value").arg(trimmed);
        }
        const QString key = trimmed.left(eq).trimmed();
        if (key.isEmpty()) {
            return QStringLiteral("parameter line '%1' has an empty key").arg(trimmed);
        }
        if (isManagedTransitionParam(key)) {
            return QStringLiteral("'%1' is managed by the timeline, not a free parameter").arg(key);
        }
        if (seen.contains(key)) {
            return QStringLiteral("parameter '%1' is listed more than once").arg(key);
        }
        seen.insert(key);
    }
    return QString();
}

// ---------------------------------------------------------------------------
// JlCutDialog

JlCutDialog::JlCutDialog(const QString &trackId, const QString &outgoingId,
                         const QString &incomingId, QWidget *parent)
    : FramelessDialog(parent), m_outgoingId(outgoingId), m_incomingId(incomingId) {
    setWindowTitle(QStringLiteral("J/L Cut"));
    auto *layout = new QVBoxLayout(this);
    auto *form = new QFormLayout();

    auto *cutLabel = new QLabel(
        QStringLiteral("%1  ->  %2  on %3").arg(outgoingId, incomingId, trackId), this);
    cutLabel->setObjectName(QStringLiteral("jlCutCut"));
    form->addRow(QStringLiteral("Cut point"), cutLabel);

    m_frames = new QSpinBox(this);
    m_frames->setObjectName(QStringLiteral("jlCutFrames"));
    m_frames->setRange(-3600, 3600);
    m_frames->setValue(10);
    m_frames->setSuffix(QStringLiteral(" frames"));
    m_frames->setToolTip(QStringLiteral(
        "Positive: J-cut - the incoming clip's audio starts earlier than its picture. "
        "Negative: L-cut - the outgoing clip's audio runs past the cut. "
        "Source handles on the audio clips must cover the offset."));
    form->addRow(QStringLiteral("Offset"), m_frames);
    layout->addLayout(form);

    m_preview = new QLabel(this);
    m_preview->setObjectName(QStringLiteral("jlCutPreview"));
    m_preview->setWordWrap(true);
    layout->addWidget(m_preview);

    auto *hint = new QLabel(
        QStringLiteral("Only the audio track's clips move; video cuts stay where they are. "
                       "The cut is committed as one undoable edit."),
        this);
    hint->setWordWrap(true);
    layout->addWidget(hint);

    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, this);
    layout->addWidget(buttons);
    connect(buttons, &QDialogButtonBox::accepted, this, [this] {
        const QString error = validate();
        if (!error.isEmpty()) {
            QMessageBox::warning(this, windowTitle(), error);
            return;
        }
        accept();
    });
    connect(buttons, &QDialogButtonBox::rejected, this, &QDialog::reject);
    connect(m_frames, QOverload<int>::of(&QSpinBox::valueChanged), this,
            [this](int) { updatePreview(); });
    updatePreview();
}

int JlCutDialog::frames() const {
    return m_frames ? m_frames->value() : 0;
}

void JlCutDialog::setFrames(int frames) {
    if (m_frames) {
        m_frames->setValue(frames);
    }
}

QString JlCutDialog::validate() const {
    if (!m_frames || m_frames->value() == 0) {
        return QStringLiteral("Offset must be non-zero: positive makes a J-cut, negative an L-cut.");
    }
    return QString();
}

void JlCutDialog::updatePreview() {
    if (!m_preview || !m_frames) {
        return;
    }
    const int frames = m_frames->value();
    if (frames > 0) {
        m_preview->setText(QStringLiteral("J-cut: %1 audio starts %2 frames before the picture cut (%3 -> %4).")
                               .arg(m_incomingId)
                               .arg(frames)
                               .arg(m_outgoingId, m_incomingId));
    } else if (frames < 0) {
        m_preview->setText(QStringLiteral("L-cut: %1 audio runs %2 frames past the picture cut (%3 -> %4).")
                               .arg(m_outgoingId)
                               .arg(-frames)
                               .arg(m_outgoingId, m_incomingId));
    } else {
        m_preview->setText(QStringLiteral("Offset 0 would not move the cut."));
    }
}

// ---------------------------------------------------------------------------
// RenderDialog

RenderDialog::RenderDialog(const QString &suggestedPath, int durationFrames,
                           bool hasZone, int zoneStart, int zoneDuration, int playhead,
                           QWidget *parent, const QJsonArray &presets,
                           const QJsonObject &initialParams)
    : FramelessDialog(parent),
      m_presets(presets),
      m_hasZone(hasZone),
      m_duration(qMax(1, durationFrames)),
      m_zoneStart(zoneStart),
      m_zoneDuration(zoneDuration),
      m_playhead(playhead) {
    setWindowTitle(QStringLiteral("Render"));
    auto *layout = new QVBoxLayout(this);
    m_formWidget = new QWidget(this);
    auto *form = new QFormLayout(m_formWidget);
    form->setContentsMargins(0, 0, 0, 0);

    auto *pathRow = new QHBoxLayout();
    m_path = new QLineEdit(suggestedPath, this);
    auto *browse = new QPushButton(QStringLiteral("Browse..."), this);
    pathRow->addWidget(m_path, 1);
    pathRow->addWidget(browse);
    form->addRow(QStringLiteral("Output"), pathRow);
    connect(browse, &QPushButton::clicked, this, [this] {
        const bool sequence = format() == QStringLiteral("png_sequence");
        const QString file = QFileDialog::getSaveFileName(
            this,
            sequence ? QStringLiteral("Render PNG sequence") : QStringLiteral("Render to MP4"),
            m_path->text(),
            sequence ? QStringLiteral("PNG sequence frame (frame-00001.png)")
                     : QStringLiteral("MP4 Video (*.mp4)"));
        if (!file.isEmpty()) {
            m_path->setText(file);
        }
    });

    m_range = new QComboBox(this);
    m_range->addItem(QStringLiteral("Whole project"));
    m_range->addItem(QStringLiteral("Zone"));
    m_range->addItem(QStringLiteral("Custom range"));
    if (hasZone) {
        m_range->setItemText(1, QStringLiteral("Zone (%1 frames from %2)").arg(zoneDuration).arg(zoneStart));
    } else {
        m_range->setItemText(1, QStringLiteral("Zone (not set)"));
    }
    m_range->setCurrentIndex(2);
    form->addRow(QStringLiteral("Range"), m_range);

    m_start = new QSpinBox(this);
    m_start->setRange(0, qMax(0, m_duration - 1));
    m_start->setSuffix(QStringLiteral(" f"));
    form->addRow(QStringLiteral("Start frame"), m_start);

    m_frames = new QSpinBox(this);
    m_frames->setRange(1, m_duration);
    m_frames->setSuffix(QStringLiteral(" frames"));
    form->addRow(QStringLiteral("Frames"), m_frames);

    // Export preset picker (built-in presets come from `render.presets`).
    m_presetId = new QComboBox(this);
    m_presetId->addItem(QStringLiteral("Custom settings"), QString());
    for (const QJsonValue &value : presets) {
        const QJsonObject preset = value.toObject();
        m_presetId->addItem(preset.value(QStringLiteral("name")).toString(),
                            preset.value(QStringLiteral("id")).toString());
    }
    form->addRow(QStringLiteral("Export preset"), m_presetId);
    m_presetHint = new QLabel(this);
    m_presetHint->setObjectName(QStringLiteral("hintLabel"));
    m_presetHint->setWordWrap(true);
    m_presetHint->setVisible(false);
    form->addRow(QString(), m_presetHint);

    m_format = new QComboBox(this);
    m_format->addItem(QStringLiteral("MP4 video (H.264 + AAC)"), QStringLiteral("mp4"));
    m_format->addItem(QStringLiteral("PNG image sequence (frame-%05d.png)"),
                      QStringLiteral("png_sequence"));
    form->addRow(QStringLiteral("Format"), m_format);

    m_preset = new QComboBox(this);
    m_preset->addItems({QStringLiteral("ultrafast"), QStringLiteral("superfast"),
                        QStringLiteral("veryfast"), QStringLiteral("faster"),
                        QStringLiteral("fast"), QStringLiteral("medium")});
    m_preset->setCurrentIndex(2);
    form->addRow(QStringLiteral("H.264 preset"), m_preset);

    m_crf = new QSpinBox(this);
    m_crf->setRange(0, 51);
    m_crf->setValue(23);
    m_crf->setToolTip(QStringLiteral("Lower is better quality and bigger files (23 is a good default)."));
    form->addRow(QStringLiteral("Quality (CRF)"), m_crf);

    m_audio = new QCheckBox(QStringLiteral("Include audio"), this);
    m_audio->setChecked(true);
    form->addRow(QString(), m_audio);

    m_draft = new QCheckBox(QStringLiteral("Draft (downscaled, half resolution, fast)"), this);
    m_draft->setChecked(false);
    form->addRow(QString(), m_draft);

    m_enqueue = new QCheckBox(QStringLiteral("Add to render queue (render in the background later)"), this);
    m_enqueue->setChecked(false);
    form->addRow(QString(), m_enqueue);
    layout->addWidget(m_formWidget);

    // Progress mode: shown instead of the options while a direct render runs.
    m_progressLabel = new QLabel(this);
    m_progressLabel->setObjectName(QStringLiteral("renderProgressLabel"));
    m_progressLabel->setTextFormat(Qt::PlainText);
    m_progressLabel->setWordWrap(true);
    m_progressLabel->setVisible(false);
    layout->addWidget(m_progressLabel);

    m_progress = new QProgressBar(this);
    m_progress->setObjectName(QStringLiteral("renderProgress"));
    m_progress->setRange(0, 100);
    m_progress->setValue(0);
    m_progress->setTextVisible(true);
    m_progress->setVisible(false);
    layout->addWidget(m_progress);

    m_sizeEstimate = new QLabel(this);
    m_sizeEstimate->setObjectName(QStringLiteral("renderSizeEstimate"));
    m_sizeEstimate->setWordWrap(true);
    layout->addWidget(m_sizeEstimate);

    m_error = new QLabel(this);
    m_error->setObjectName(QStringLiteral("renderError"));
    m_error->setWordWrap(true);
    m_error->setStyleSheet(QStringLiteral("color: #e5484d;"));
    m_error->setVisible(false);
    layout->addWidget(m_error);

    m_buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, this);
    m_okButton = m_buttons->button(QDialogButtonBox::Ok);
    m_cancelButton = m_buttons->button(QDialogButtonBox::Cancel);
    connect(m_buttons, &QDialogButtonBox::accepted, this, [this] {
        if (m_rendering) {
            return;
        }
        refreshValidation();
        if (!validate().isEmpty()) {
            return;
        }
        if (m_deferAccept) {
            emit renderRequested();
        } else {
            accept();
        }
    });
    connect(m_buttons, &QDialogButtonBox::rejected, this, [this] { reject(); });
    layout->addWidget(m_buttons);

    connect(m_range, QOverload<int>::of(&QComboBox::currentIndexChanged), this,
            [this](int) {
                syncRangeWidgets();
                refreshValidation();
            });
    connect(m_presetId, QOverload<int>::of(&QComboBox::currentIndexChanged), this,
            [this](int index) {
                applyPresetId(m_presetId->itemData(index).toString());
                refreshValidation();
            });
    connect(m_format, QOverload<int>::of(&QComboBox::currentIndexChanged), this,
            [this](int) {
                syncFormatWidgets();
                refreshValidation();
            });
    connect(m_path, &QLineEdit::textChanged, this, [this](const QString &) {
        refreshValidation();
    });
    connect(m_start, QOverload<int>::of(&QSpinBox::valueChanged), this, [this](int value) {
        const int remaining = qMax(1, m_duration - value);
        const QSignalBlocker blocker(m_frames);
        m_frames->setMaximum(remaining);
        if (m_frames->value() > remaining) {
            m_frames->setValue(remaining);
        }
        refreshValidation();
    });
    const auto refreshOnChange = [this] { refreshValidation(); };
    connect(m_frames, QOverload<int>::of(&QSpinBox::valueChanged), this, refreshOnChange);
    connect(m_preset, QOverload<int>::of(&QComboBox::currentIndexChanged), this, refreshOnChange);
    connect(m_crf, QOverload<int>::of(&QSpinBox::valueChanged), this, refreshOnChange);
    connect(m_audio, &QCheckBox::toggled, this, refreshOnChange);
    connect(m_draft, &QCheckBox::toggled, this, refreshOnChange);
    m_start->setValue(playhead);
    syncRangeWidgets();
    syncFormatWidgets();
    if (!initialParams.isEmpty()) {
        applyParams(initialParams);
    }
    refreshValidation();
}

void RenderDialog::setDeferAccept(bool defer) {
    m_deferAccept = defer;
}

void RenderDialog::beginRenderProgress() {
    m_rendering = true;
    m_cancelPending = false;
    if (m_formWidget) {
        m_formWidget->setVisible(false);
    }
    if (m_sizeEstimate) {
        m_sizeEstimate->setVisible(false);
    }
    if (m_error) {
        m_error->setText(QString());
        m_error->setVisible(false);
    }
    if (m_progressLabel) {
        m_progressLabel->setText(QStringLiteral("Starting render..."));
        m_progressLabel->setVisible(true);
    }
    if (m_progress) {
        m_progress->setValue(0);
        m_progress->setFormat(QStringLiteral("%p%"));
        m_progress->setVisible(true);
    }
    if (m_okButton) {
        m_okButton->setVisible(false);
    }
    if (m_cancelButton) {
        m_cancelButton->setText(QStringLiteral("Cancel render"));
        m_cancelButton->setEnabled(true);
    }
}

void RenderDialog::setRenderProgress(int percent, qint64 framesDone, qint64 framesTotal) {
    const int clamped = qBound(0, percent, 100);
    if (m_progress) {
        m_progress->setValue(clamped);
    }
    if (!m_cancelPending && m_progressLabel && framesTotal > 0) {
        m_progressLabel->setText(QStringLiteral("Rendering frame %1 of %2 (%3%)")
                                     .arg(qMin(framesDone, framesTotal))
                                     .arg(framesTotal)
                                     .arg(clamped));
    }
}

void RenderDialog::setRenderStatus(const QString &text) {
    if (m_progressLabel) {
        m_progressLabel->setText(text);
    }
}

void RenderDialog::allowCancelAgain() {
    m_cancelPending = false;
    if (m_cancelButton) {
        m_cancelButton->setEnabled(true);
    }
    setRenderStatus(QStringLiteral("Rendering..."));
}

void RenderDialog::endRenderProgress(const QString &errorText) {
    m_rendering = false;
    m_cancelPending = false;
    if (m_progressLabel) {
        m_progressLabel->setText(QString());
        m_progressLabel->setVisible(false);
    }
    if (m_progress) {
        m_progress->setValue(0);
        m_progress->setVisible(false);
    }
    if (m_formWidget) {
        m_formWidget->setVisible(true);
    }
    if (m_sizeEstimate) {
        m_sizeEstimate->setVisible(true);
    }
    if (m_okButton) {
        m_okButton->setVisible(true);
    }
    if (m_cancelButton) {
        m_cancelButton->setText(QStringLiteral("Cancel"));
        m_cancelButton->setEnabled(true);
    }
    refreshValidation();
    if (m_error && !errorText.isEmpty()) {
        m_error->setText(errorText);
        m_error->setVisible(true);
    }
}

void RenderDialog::reject() {
    if (m_rendering) {
        if (!m_cancelPending) {
            m_cancelPending = true;
            if (m_cancelButton) {
                m_cancelButton->setEnabled(false);
            }
            setRenderStatus(QStringLiteral("Cancelling render..."));
            emit cancelRequested();
        }
        return;
    }
    FramelessDialog::reject();
}

void RenderDialog::applyPresetId(const QString &id) {
    if (id.isEmpty()) {
        // Back to custom: keep the current settings and hint.
        m_presetHint->setVisible(false);
        return;
    }
    for (const QJsonValue &value : m_presets) {
        const QJsonObject preset = value.toObject();
        if (preset.value(QStringLiteral("id")).toString() != id) {
            continue;
        }
        const QString presetFormat = preset.value(QStringLiteral("format")).toString(QStringLiteral("mp4"));
        setFormat(presetFormat);
        const QString x264 = preset.value(QStringLiteral("preset")).toString();
        if (!x264.isEmpty()) {
            setPreset(x264);
            setCrf(preset.value(QStringLiteral("crf")).toInt(23));
        }
        setIncludeAudio(preset.value(QStringLiteral("audio")).toBool(true));
        m_presetHint->setText(preset.value(QStringLiteral("description")).toString());
        m_presetHint->setVisible(true);
        return;
    }
    m_presetHint->setVisible(false);
}

void RenderDialog::syncFormatWidgets() {
    const bool sequence = format() == QStringLiteral("png_sequence");
    m_preset->setEnabled(!sequence);
    m_crf->setEnabled(!sequence);
    m_audio->setEnabled(!sequence);
    m_audio->setToolTip(sequence ? QStringLiteral("PNG image sequences have no audio stream")
                                 : QString());
    if (sequence) {
        m_draft->setEnabled(false);
        m_draft->setChecked(false);
    } else {
        m_draft->setEnabled(true);
    }
    // Keep the suggested output path consistent with the format.
    const QString path = m_path->text().trimmed();
    if (sequence && path.endsWith(QStringLiteral(".mp4"), Qt::CaseInsensitive)) {
        m_path->setText(path.left(path.size() - 4) + QStringLiteral("-frame-%05d.png"));
    } else if (!sequence && path.contains(QStringLiteral("%"))) {
        const int cut = path.lastIndexOf(QLatin1Char('/'));
        const int slash = path.lastIndexOf(QLatin1Char('\\'));
        const int dirEnd = qMax(cut, slash);
        m_path->setText((dirEnd >= 0 ? path.left(dirEnd + 1) : QString()) + QStringLiteral("render.mp4"));
    }
}

void RenderDialog::syncRangeWidgets() {
    const int index = m_range->currentIndex();
    if (index == 0) {
        m_start->setValue(0);
        m_frames->setValue(m_duration);
        m_start->setEnabled(false);
        m_frames->setEnabled(false);
    } else if (index == 1) {
        if (m_hasZone && m_zoneDuration > 0) {
            m_start->setValue(qBound(0, m_zoneStart, qMax(0, m_duration - 1)));
            m_frames->setValue(qBound(1, m_zoneDuration, m_duration));
        }
        m_start->setEnabled(false);
        m_frames->setEnabled(false);
    } else {
        m_start->setEnabled(true);
        m_frames->setEnabled(true);
    }
    const int remaining = qMax(1, m_duration - m_start->value());
    m_frames->setMaximum(remaining);
    if (m_frames->value() > remaining) {
        m_frames->setValue(remaining);
    }
}

QString RenderDialog::format() const {
    return m_format->currentData().toString();
}

QString RenderDialog::method() const {
    if (m_editMode) {
        return QStringLiteral("render.update");
    }
    if (m_enqueue->isChecked()) {
        return QStringLiteral("render.enqueue");
    }
    return m_draft->isChecked() ? QStringLiteral("render.draft") : QStringLiteral("render.start");
}

void RenderDialog::setEstimateProfile(int fps, int width, int height) {
    m_profileFps = qMax(1, fps);
    m_profileWidth = qMax(1, width);
    m_profileHeight = qMax(1, height);
    refreshValidation();
}

void RenderDialog::setFreeSpaceOverride(qint64 bytes) {
    m_freeSpaceOverride = bytes;
    refreshValidation();
}

qint64 RenderDialog::estimateBytes() const {
    const int frames = qMax(0, m_frames->value());
    if (frames == 0) {
        return 0;
    }
    const double width = m_profileWidth;
    const double height = m_profileHeight;
    if (format() == QStringLiteral("png_sequence")) {
        // Uncompressed-ish RGB frames are a safe upper estimate for PNG stills.
        return qRound64(static_cast<double>(frames) * width * height * 3.0);
    }
    const double fps = qMax(1, m_profileFps);
    const double seconds = static_cast<double>(frames) / fps;
    double outWidth = width;
    double outHeight = height;
    if (m_draft->isChecked()) {
        outWidth /= 2.0;
        outHeight /= 2.0;
    }
    const int crf = m_crf->value();
    const double bitsPerPixel =
        crf <= 18 ? 0.12 : crf <= 23 ? 0.07 : crf <= 28 ? 0.04 : 0.025;
    double bytes = outWidth * outHeight * fps * bitsPerPixel / 8.0 * seconds;
    if (m_audio->isChecked()) {
        bytes += 192000.0 / 8.0 * seconds;
    }
    return qMax<qint64>(1024, qRound64(bytes));
}

qint64 RenderDialog::freeSpaceBytes() const {
    if (m_freeSpaceOverride >= 0) {
        return m_freeSpaceOverride;
    }
    const QString path = m_path->text().trimmed();
    if (path.isEmpty()) {
        return -1;
    }
    const QFileInfo info(path);
    QDir dir = info.isDir() ? QDir(path) : QDir(info.absolutePath());
    while (!dir.exists()) {
        if (!dir.cdUp()) {
            return -1;
        }
    }
    const QStorageInfo storage(dir.absolutePath());
    if (!storage.isValid() || !storage.isReady()) {
        return -1;
    }
    return storage.bytesAvailable();
}

void RenderDialog::refreshValidation() {
    if (m_sizeEstimate) {
        const qint64 estimate = estimateBytes();
        const qint64 free = freeSpaceBytes();
        QString text = QStringLiteral("Estimated output: %1").arg(formatByteSize(estimate));
        if (free >= 0) {
            text += QStringLiteral("  ·  %1 free").arg(formatByteSize(free));
            if (estimate > free) {
                text += QStringLiteral("  ·  not enough space");
            }
        }
        m_sizeEstimate->setText(text);
    }
    const QString error = validate();
    if (m_error) {
        m_error->setText(error);
        m_error->setVisible(!error.isEmpty());
    }
    if (m_buttons) {
        if (QPushButton *ok = m_buttons->button(QDialogButtonBox::Ok)) {
            ok->setEnabled(error.isEmpty());
        }
    }
}

void RenderDialog::applyParams(const QJsonObject &params) {
    const QString out = params.value(QStringLiteral("out")).toString();
    if (!out.isEmpty()) {
        m_path->setText(out);
    }
    const QString fmt = params.value(QStringLiteral("format")).toString();
    if (!fmt.isEmpty()) {
        setFormat(fmt);
    } else {
        setFormat(QStringLiteral("mp4"));
    }
    const QString presetId = params.value(QStringLiteral("preset_id")).toString();
    if (!presetId.isEmpty()) {
        setPresetId(presetId);
    } else if (m_presetId->count() > 0) {
        m_presetId->setCurrentIndex(0);
    }
    const QString preset = params.value(QStringLiteral("preset")).toString();
    if (!preset.isEmpty()) {
        setPreset(preset);
    }
    if (params.contains(QStringLiteral("crf"))) {
        setCrf(params.value(QStringLiteral("crf")).toInt(23));
    }
    if (params.contains(QStringLiteral("no_audio"))) {
        setIncludeAudio(!params.value(QStringLiteral("no_audio")).toBool(false));
    }
    if (params.contains(QStringLiteral("start")) && params.contains(QStringLiteral("frames"))) {
        const int start = qBound(0, params.value(QStringLiteral("start")).toInt(0),
                                 qMax(0, m_duration - 1));
        int frames = params.value(QStringLiteral("frames")).toInt(m_duration);
        frames = qBound(1, frames, qMax(1, m_duration - start));
        if (start == 0 && frames == m_duration) {
            m_range->setCurrentIndex(0);
        } else if (m_hasZone && m_zoneDuration > 0 && start == m_zoneStart
                   && frames == m_zoneDuration) {
            m_range->setCurrentIndex(1);
        } else {
            setCustomRange(start, frames);
        }
    }
    refreshValidation();
}

void RenderDialog::setEditMode(bool edit) {
    m_editMode = edit;
    if (!m_enqueue) {
        return;
    }
    if (edit) {
        setWindowTitle(QStringLiteral("Edit Render Job"));
        m_enqueue->setText(QStringLiteral("Update the selected queued job"));
        m_enqueue->setChecked(true);
        m_enqueue->setEnabled(false);
    } else {
        setWindowTitle(QStringLiteral("Render"));
        m_enqueue->setText(QStringLiteral("Add to render queue (render in the background later)"));
        m_enqueue->setEnabled(true);
    }
    refreshValidation();
}

QJsonObject RenderDialog::params() const {
    QJsonObject result;
    result.insert(QStringLiteral("out"), m_path->text().trimmed());
    result.insert(QStringLiteral("start"), m_start->value());
    result.insert(QStringLiteral("frames"), m_frames->value());
    const QString presetId = m_presetId->currentData().toString();
    if (!presetId.isEmpty()) {
        result.insert(QStringLiteral("preset_id"), presetId);
    }
    if (format() == QStringLiteral("png_sequence")) {
        result.insert(QStringLiteral("format"), QStringLiteral("png_sequence"));
        result.insert(QStringLiteral("no_audio"), true);
    } else {
        result.insert(QStringLiteral("preset"), m_preset->currentText());
        result.insert(QStringLiteral("crf"), m_crf->value());
        result.insert(QStringLiteral("no_audio"), !m_audio->isChecked());
    }
    return result;
}

QString RenderDialog::validate() const {
    if (m_path->text().trimmed().isEmpty()) {
        return QStringLiteral("choose an output file");
    }
    if (format() == QStringLiteral("png_sequence")) {
        const QString path = m_path->text().trimmed();
        if (!path.contains(QLatin1Char('%'))) {
            return QStringLiteral("PNG sequences need a numbered pattern like frame-%05d.png");
        }
    }
    if (m_start->value() >= m_duration) {
        return QStringLiteral("start frame is at or beyond the end of the project");
    }
    const qint64 estimate = estimateBytes();
    const qint64 free = freeSpaceBytes();
    if (free >= 0 && estimate > free) {
        return QStringLiteral("not enough disk space: the render needs about %1 but only %2 is free")
            .arg(formatByteSize(estimate), formatByteSize(free));
    }
    return QString();
}

void RenderDialog::setFormat(const QString &format) {
    const int index = m_format->findData(format);
    if (index >= 0) {
        m_format->setCurrentIndex(index);
    }
}
void RenderDialog::setPresetId(const QString &id) {
    const int index = m_presetId->findData(id);
    if (index >= 0) {
        m_presetId->setCurrentIndex(index);
    }
}
void RenderDialog::setEnqueue(bool enqueue) { m_enqueue->setChecked(enqueue); }
void RenderDialog::setOutputPath(const QString &path) { m_path->setText(path); }
void RenderDialog::setRangeIndex(int index) {
    if (index >= 0 && index < m_range->count()) {
        m_range->setCurrentIndex(index);
    }
}
void RenderDialog::setCustomRange(int start, int frames) {
    m_range->setCurrentIndex(2);
    m_start->setValue(start);
    m_frames->setValue(frames);
}
void RenderDialog::setPreset(const QString &preset) {
    const int index = m_preset->findText(preset);
    if (index >= 0) {
        m_preset->setCurrentIndex(index);
    }
}
void RenderDialog::setCrf(int crf) { m_crf->setValue(crf); }
void RenderDialog::setIncludeAudio(bool include) { m_audio->setChecked(include); }
void RenderDialog::setDraft(bool draft) { m_draft->setChecked(draft); }

// ---------------------------------------------------------------------------
// RecoveryDialog

QString recoverySummaryText(const QJsonObject &recovery) {
    QStringList lines;
    const bool pending = recovery.value(QStringLiteral("pending")).toBool();
    lines << QStringLiteral("Session state: %1")
                 .arg(pending ? QStringLiteral("needs attention") : QStringLiteral("clean"));
    lines << QStringLiteral("Revision %1  ·  %2 journal entries")
                 .arg(recovery.value(QStringLiteral("revision")).toInt())
                 .arg(recovery.value(QStringLiteral("journal_entries")).toInt());
    const QString note = recovery.value(QStringLiteral("note")).toString();
    if (!note.isEmpty()) {
        lines << note;
    }
    const QJsonValue autosave = recovery.value(QStringLiteral("autosave"));
    if (autosave.isObject()) {
        const QJsonObject meta = autosave.toObject();
        lines << QStringLiteral("Autosave: revision %1 (%2)")
                     .arg(meta.value(QStringLiteral("revision")).toInt())
                     .arg(recovery.value(QStringLiteral("autosave_current")).toBool()
                              ? QStringLiteral("matches current project")
                              : QStringLiteral("behind the journal"));
    } else {
        lines << QStringLiteral("Autosave: none");
    }
    lines << QStringLiteral("Torn journal bytes: %1")
                 .arg(recovery.value(QStringLiteral("torn_journal_bytes")).toInt());
    lines << QStringLiteral("Working file out of date: %1")
                 .arg(recovery.value(QStringLiteral("working_stale")).toBool() ? QStringLiteral("yes")
                                                                                : QStringLiteral("no"));
    const QJsonArray stale = recovery.value(QStringLiteral("stale_temp_files")).toArray();
    if (stale.isEmpty()) {
        lines << QStringLiteral("Stale temp files: none");
    } else {
        QStringList names;
        for (const QJsonValue &value : stale) {
            names << value.toString();
        }
        lines << QStringLiteral("Stale temp files: %1").arg(names.join(QStringLiteral(", ")));
    }
    const QJsonArray backups = recovery.value(QStringLiteral("backups")).toArray();
    lines << (backups.isEmpty()
                  ? QStringLiteral("Archived backups: none")
                  : QStringLiteral("Archived backups: %1").arg(backups.size()));
    for (const QJsonValue &value : backups) {
        lines << QStringLiteral("  • %1").arg(value.toString());
    }
    const QJsonArray snapshots = recovery.value(QStringLiteral("snapshots")).toArray();
    lines << QStringLiteral("Named snapshots: %1").arg(snapshots.size());
    const QJsonObject lock = recovery.value(QStringLiteral("lock")).toObject();
    if (lock.value(QStringLiteral("stale")).toBool()) {
        lines << QStringLiteral("Lock: stale lock left by PID %1")
                     .arg(lock.value(QStringLiteral("pid")).toInt());
    }
    return lines.join(QStringLiteral("\n"));
}

RecoveryDialog::RecoveryDialog(const QJsonObject &recovery, QWidget *parent)
    : FramelessDialog(parent) {
    setWindowTitle(QStringLiteral("Recover Session"));
    setMinimumWidth(560);
    auto *layout = new QVBoxLayout(this);
    layout->setContentsMargins(18, 16, 18, 16);
    layout->setSpacing(12);

    auto *heading = new QLabel(QStringLiteral("This session was not closed cleanly"), this);
    QFont headingFont = heading->font();
    headingFont.setPixelSize(16);
    headingFont.setWeight(QFont::DemiBold);
    heading->setFont(headingFont);
    layout->addWidget(heading);

    auto *intro = new QLabel(
        QStringLiteral("wide.video can replay the journal and repair the session before opening it. "
                       "Everything committed is kept; recovery never rewinds to an older autosave."),
        this);
    intro->setObjectName(QStringLiteral("hint"));
    intro->setWordWrap(true);
    layout->addWidget(intro);

    m_summary = new QLabel(recoverySummaryText(recovery), this);
    m_summary->setObjectName(QStringLiteral("recoverySummary"));
    m_summary->setTextInteractionFlags(Qt::TextSelectableByMouse);
    m_summary->setWordWrap(true);
    layout->addWidget(m_summary);

    auto *buttons = new QHBoxLayout();
    m_cancel = new QPushButton(QStringLiteral("Cancel"), this);
    m_readOnly = new QPushButton(QStringLiteral("Open Read-Only"), this);
    m_recover = new QPushButton(QStringLiteral("Recover"), this);
    m_recover->setObjectName(QStringLiteral("primaryButton"));
    m_recover->setDefault(true);
    buttons->addStretch(1);
    buttons->addWidget(m_cancel);
    buttons->addWidget(m_readOnly);
    buttons->addWidget(m_recover);
    layout->addLayout(buttons);

    connect(m_cancel, &QPushButton::clicked, this, [this] {
        m_choice = Cancel;
        reject();
    });
    connect(m_readOnly, &QPushButton::clicked, this, [this] {
        m_choice = ReadOnly;
        accept();
    });
    connect(m_recover, &QPushButton::clicked, this, [this] {
        m_choice = Recover;
        accept();
    });
}

QString RecoveryDialog::summaryText() const {
    return m_summary ? m_summary->text() : QString();
}

// ---------------------------------------------------------------------------
// SettingsDialog

namespace {

struct ProfilePreset {
    const char *name;
    int width;
    int height;
    int num;
    int den;
};

const ProfilePreset kPresets[] = {
    {"Custom", 0, 0, 0, 0},
    {"HD 1080p 25", 1920, 1080, 25, 1},
    {"HD 1080p 50", 1920, 1080, 50, 1},
    {"HD 1080p 60", 1920, 1080, 60, 1},
    {"UHD 4K 30", 3840, 2160, 30, 1},
    {"UHD 4K 60", 3840, 2160, 60, 1},
    {"Vertical 1080x1920 30", 1080, 1920, 30, 1},
    {"Vertical 1080x1920 60", 1080, 1920, 60, 1},
};

int gcdInt(int a, int b) {
    while (b != 0) {
        const int t = a % b;
        a = b;
        b = t;
    }
    return a == 0 ? 1 : a;
}

QFrame *settingsDivider(QWidget *parent, const QString &objectName) {
    auto *divider = new QFrame(parent);
    divider->setObjectName(objectName);
    divider->setProperty("settingsDivider", true);
    divider->setFrameShape(QFrame::NoFrame);
    divider->setFixedHeight(1);
    return divider;
}

QString defaultSettingsProjectDir() {
    QString docs = QStandardPaths::writableLocation(QStandardPaths::DocumentsLocation);
    if (docs.isEmpty()) {
        docs = QDir::homePath();
    }
    return QDir(docs).filePath(QStringLiteral("wide.video"));
}

void appendSettingsWidgetText(QWidget *widget, QStringList *parts) {
    if (!widget) {
        return;
    }
    const auto add = [parts](const QString &value) {
        const QString trimmed = value.trimmed();
        if (!trimmed.isEmpty()) {
            parts->append(trimmed);
        }
    };
    add(widget->objectName());
    add(widget->accessibleName());
    add(widget->toolTip());
    if (auto *label = qobject_cast<QLabel *>(widget)) {
        add(label->text());
    } else if (auto *edit = qobject_cast<QLineEdit *>(widget)) {
        add(edit->text());
        add(edit->placeholderText());
    } else if (auto *combo = qobject_cast<QComboBox *>(widget)) {
        for (int i = 0; i < combo->count(); ++i) {
            add(combo->itemText(i));
        }
    } else if (auto *check = qobject_cast<QCheckBox *>(widget)) {
        add(check->text());
    } else if (auto *button = qobject_cast<QPushButton *>(widget)) {
        add(button->text());
    } else if (auto *spin = qobject_cast<QSpinBox *>(widget)) {
        add(spin->text());
    } else if (auto *dspin = qobject_cast<QDoubleSpinBox *>(widget)) {
        add(dspin->text());
    }
    const QList<QWidget *> children = widget->findChildren<QWidget *>();
    for (QWidget *child : children) {
        appendSettingsWidgetText(child, parts);
    }
}

QString settingsWidgetSearchText(QWidget *widget) {
    QStringList parts;
    appendSettingsWidgetText(widget, &parts);
    return parts.join(QLatin1Char(' '));
}

void collectSettingsLayoutWidgets(QLayout *layout, QVector<QWidget *> *out) {
    if (!layout) {
        return;
    }
    for (int i = 0; i < layout->count(); ++i) {
        QLayoutItem *item = layout->itemAt(i);
        if (QWidget *widget = item->widget()) {
            out->append(widget);
        } else if (QLayout *child = item->layout()) {
            collectSettingsLayoutWidgets(child, out);
        }
    }
}

} // namespace

SettingsDialog::SettingsDialog(const QString &widevideoPath, const QJsonObject &projectProfile,
                               bool hasProject, QWidget *parent)
    : FramelessDialog(parent),
      m_base(projectProfile),
      m_hasProject(hasProject),
      m_defaultWidevideo(widevideoPath) {
    setObjectName(QStringLiteral("settingsDialog"));
    // The content area carries the Settings heading, so the window title stays
    // the app name instead of repeating the label in the custom title bar.
    setWindowTitle(QStringLiteral("wide.video"));
    setModal(true);
    setMinimumWidth(620);
    resize(660, 560);

    QSettings saved;
    const QString defaultDir = saved.value(QStringLiteral("launcher/defaultDir"),
                                           Launcher::defaultProjectDir()).toString();
    const QString themePreference = saved.value(QStringLiteral("ui/theme"), QStringLiteral("system"))
                                        .toString().trimmed().toLower();
    const QString densityPreference = saved.value(QStringLiteral("ui/density"),
                                                  QStringLiteral("comfortable"))
                                          .toString().trimmed().toLower();
    const bool skip = saved.value(QStringLiteral("launcher/skip"), false).toBool();
    const bool openLast = saved.value(QStringLiteral("launcher/openLast"), false).toBool();
    const QString savedExe = saved.value(QStringLiteral("launcher/widevideoExe")).toString();

    auto *layout = new QVBoxLayout(this);
    layout->setContentsMargins(22, 18, 22, 16);
    layout->setSpacing(12);

    auto *title = new QLabel(QStringLiteral("Settings"), this);
    title->setObjectName(QStringLiteral("settingsDialogTitle"));
    layout->addWidget(title);

    m_search = new QLineEdit(this);
    m_search->setObjectName(QStringLiteral("settingsSearch"));
    m_search->setPlaceholderText(QStringLiteral("Search settings"));
    m_search->setClearButtonEnabled(true);
    m_search->setAccessibleName(QStringLiteral("Search settings"));
    m_search->setToolTip(QStringLiteral("Filter settings categories and rows by name"));
    layout->addWidget(m_search);

    auto *categoryRow = new QHBoxLayout();
    categoryRow->setContentsMargins(0, 2, 0, 0);
    categoryRow->setSpacing(4);
    m_categories = new QButtonGroup(this);
    m_categories->setExclusive(true);
    auto addCategory = [this, categoryRow](const QString &text, const QString &iconName,
                                           const QString &objectName, int id) {
        auto *button = new QPushButton(text, this);
        button->setObjectName(objectName);
        button->setProperty("settingsCategory", true);
        button->setCheckable(true);
        button->setAccessibleName(text + QStringLiteral(" settings"));
        Icons::setButtonIcon(button, iconName, 15, true);
        m_categories->addButton(button, id);
        categoryRow->addWidget(button);
        m_categoryButtons.append(button);
        m_categoryNames.append(text);
        return button;
    };
    QPushButton *generalButton = addCategory(QStringLiteral("General"), QStringLiteral("house"),
                                             QStringLiteral("settingsCategoryGeneral"), 0);
    addCategory(QStringLiteral("Project"), QStringLiteral("clapperboard"),
                QStringLiteral("settingsCategoryProject"), 1);
    addCategory(QStringLiteral("Appearance"), QStringLiteral("palette"),
                QStringLiteral("settingsCategoryAppearance"), 2);
    categoryRow->addStretch(1);
    layout->addLayout(categoryRow);

    layout->addWidget(settingsDivider(this, QStringLiteral("settingsCategoryDivider")));

    m_pages = new QStackedWidget(this);
    m_pages->setObjectName(QStringLiteral("settingsPages"));
    layout->addWidget(m_pages, 1);

    m_noResults = new QLabel(this);
    m_noResults->setObjectName(QStringLiteral("settingsNoResults"));
    m_noResults->setAlignment(Qt::AlignCenter);
    m_noResults->setWordWrap(true);
    m_noResults->setMinimumHeight(120);
    m_noResults->hide();
    layout->addWidget(m_noResults, 1);

    auto makePage = [this](const QString &objectName, QVBoxLayout **outLayout) {
        auto *scroll = new QScrollArea(this);
        scroll->setObjectName(objectName + QStringLiteral("Scroll"));
        scroll->setProperty("settingsPage", true);
        scroll->setWidgetResizable(true);
        scroll->setFrameShape(QFrame::NoFrame);
        auto *page = new QWidget(scroll);
        page->setObjectName(objectName);
        auto *pageLayout = new QVBoxLayout(page);
        pageLayout->setContentsMargins(0, 4, 6, 4);
        pageLayout->setSpacing(10);
        scroll->setWidget(page);
        m_pages->addWidget(scroll);
        *outLayout = pageLayout;
        return page;
    };
    auto addSectionLabel = [](QVBoxLayout *target, QWidget *page, const QString &text) {
        auto *label = new QLabel(text, page);
        label->setObjectName(QStringLiteral("sectionLabel"));
        target->addWidget(label);
    };
    auto makeForm = [] {
        auto *form = new QFormLayout();
        form->setContentsMargins(0, 0, 0, 0);
        form->setHorizontalSpacing(14);
        form->setVerticalSpacing(10);
        return form;
    };

    // ---- General: launcher defaults and startup ---------------------------
    QVBoxLayout *generalLayout = nullptr;
    QWidget *generalPage = makePage(QStringLiteral("settingsPageGeneral"), &generalLayout);
    addSectionLabel(generalLayout, generalPage, QStringLiteral("LAUNCHER DEFAULTS"));

    auto *generalForm = makeForm();

    auto *dirRow = new QWidget(generalPage);
    auto *dirLayout = new QHBoxLayout(dirRow);
    dirLayout->setContentsMargins(0, 0, 0, 0);
    dirLayout->setSpacing(6);
    m_defaultDir = new QLineEdit(defaultDir, dirRow);
    m_defaultDir->setObjectName(QStringLiteral("settingsDefaultDir"));
    m_defaultDir->setAccessibleName(QStringLiteral("Default project folder"));
    auto *dirBrowse = new QPushButton(QStringLiteral("Browse..."), dirRow);
    dirBrowse->setObjectName(QStringLiteral("settingsBrowseDir"));
    Icons::setButtonIcon(dirBrowse, QStringLiteral("folder-open"), 16, true);
    connect(dirBrowse, &QPushButton::clicked, this, [this] {
        const QString picked = QFileDialog::getExistingDirectory(
            this, QStringLiteral("Choose Default Project Folder"), m_defaultDir->text());
        if (!picked.isEmpty()) {
            m_defaultDir->setText(QDir::cleanPath(picked));
        }
    });
    dirLayout->addWidget(m_defaultDir, 1);
    dirLayout->addWidget(dirBrowse);
    generalForm->addRow(QStringLiteral("Default project folder"), dirRow);

    auto *wideRow = new QWidget(generalPage);
    auto *wideLayout = new QHBoxLayout(wideRow);
    wideLayout->setContentsMargins(0, 0, 0, 0);
    wideLayout->setSpacing(6);
    m_widevideo = new QLineEdit(widevideoPath, wideRow);
    m_widevideo->setObjectName(QStringLiteral("settingsWidevideo"));
    m_widevideo->setAccessibleName(QStringLiteral("widevideo executable"));
    m_widevideo->setToolTip(QStringLiteral("Path to widevideo.exe used to create and open sessions"));
    auto *wideBrowse = new QPushButton(QStringLiteral("Browse..."), wideRow);
    wideBrowse->setObjectName(QStringLiteral("settingsBrowseWide"));
    Icons::setButtonIcon(wideBrowse, QStringLiteral("folder-open"), 16, true);
    connect(wideBrowse, &QPushButton::clicked, this, [this] {
        const QString picked = QFileDialog::getOpenFileName(
            this, QStringLiteral("Choose widevideo Executable"), m_widevideo->text(),
            QStringLiteral("Executables (*.exe);;All files (*)"));
        if (!picked.isEmpty()) {
            m_widevideo->setText(QDir::cleanPath(picked));
        }
    });
    wideLayout->addWidget(m_widevideo, 1);
    wideLayout->addWidget(wideBrowse);
    generalForm->addRow(QStringLiteral("widevideo executable"), wideRow);
    connect(m_defaultDir, &QLineEdit::textChanged, this, &SettingsDialog::clearError);
    connect(m_widevideo, &QLineEdit::textChanged, this, &SettingsDialog::clearError);
    if (!savedExe.isEmpty() && savedExe != widevideoPath) {
        m_widevideo->setToolTip(QStringLiteral("Saved path: %1 (currently resolving to %2)")
                                  .arg(QDir::toNativeSeparators(savedExe),
                                       QDir::toNativeSeparators(widevideoPath)));
    }
    generalLayout->addLayout(generalForm);

    auto *note = new QLabel(
        QStringLiteral("If widevideo is not on PATH, point it at the widevideo.exe built from this repository."),
        generalPage);
    note->setObjectName(QStringLiteral("hint"));
    note->setWordWrap(true);
    generalLayout->addWidget(note);

    generalLayout->addWidget(settingsDivider(generalPage, QStringLiteral("settingsSectionDivider")));
    m_skip = new QCheckBox(QStringLiteral("Skip this launcher on startup"), generalPage);
    m_skip->setObjectName(QStringLiteral("settingsSkip"));
    m_skip->setChecked(skip);
    m_skip->setToolTip(QStringLiteral("Open the most recent existing project directly. The launcher still appears when no recent project is available."));
    generalLayout->addWidget(m_skip);
    m_openLast = new QCheckBox(QStringLiteral("Open Last Project on Launch"), generalPage);
    m_openLast->setObjectName(QStringLiteral("settingsOpenLast"));
    m_openLast->setChecked(openLast);
    m_openLast->setToolTip(QStringLiteral("Start straight into the newest recent project. File > Reopen Recent still lists every session."));
    generalLayout->addWidget(m_openLast);
    generalLayout->addStretch(1);

    // ---- Project: new project defaults and the open project profile --------
    QVBoxLayout *projectLayout = nullptr;
    QWidget *projectPage = makePage(QStringLiteral("settingsPageProject"), &projectLayout);
    addSectionLabel(projectLayout, projectPage, QStringLiteral("NEW PROJECTS"));

    m_defaultProfile = new ProjectProfileFields(projectPage, Launcher::defaultProjectProfile(),
                                                QStringLiteral("settingsDefaultAspect"),
                                                QStringLiteral("settingsDefaultResolution"),
                                                QStringLiteral("settingsDefaultFps"));
    m_defaultProfile->aspectField()->setAccessibleName(QStringLiteral("Default aspect ratio"));
    m_defaultProfile->resolutionField()->setAccessibleName(QStringLiteral("Default resolution"));
    m_defaultProfile->fpsField()->setAccessibleName(QStringLiteral("Default frame rate"));

    auto *defaultForm = makeForm();
    defaultForm->addRow(QStringLiteral("Aspect ratio"), m_defaultProfile->aspectField());
    defaultForm->addRow(QStringLiteral("Resolution"), m_defaultProfile->resolutionEditor());
    defaultForm->addRow(QStringLiteral("Frame rate"), m_defaultProfile->fpsEditor());
    projectLayout->addLayout(defaultForm);

    auto *defaultHint = new QLabel(
        QStringLiteral("These values seed the New Project dialog. They do not change the open project."),
        projectPage);
    defaultHint->setObjectName(QStringLiteral("hint"));
    defaultHint->setWordWrap(true);
    projectLayout->addWidget(defaultHint);

    if (m_hasProject) {
        projectLayout->addWidget(settingsDivider(projectPage, QStringLiteral("settingsSectionDivider")));
        addSectionLabel(projectLayout, projectPage, QStringLiteral("CURRENT PROJECT"));

        auto *form = makeForm();

        m_preset = new QComboBox(projectPage);
        m_preset->setObjectName(QStringLiteral("settingsProjectPreset"));
        for (const ProfilePreset &preset : kPresets) {
            m_preset->addItem(QString::fromLatin1(preset.name));
        }
        form->addRow(QStringLiteral("Preset"), m_preset);

        m_width = new QSpinBox(projectPage);
        m_width->setObjectName(QStringLiteral("settingsProjectWidth"));
        m_width->setRange(16, 16384);
        m_width->setValue(projectProfile.value(QStringLiteral("width")).toInt(1920));
        m_height = new QSpinBox(projectPage);
        m_height->setObjectName(QStringLiteral("settingsProjectHeight"));
        m_height->setRange(16, 16384);
        m_height->setValue(projectProfile.value(QStringLiteral("height")).toInt(1080));
        auto *sizeRow = new QHBoxLayout();
        sizeRow->addWidget(m_width);
        sizeRow->addWidget(new QLabel(QStringLiteral("x"), projectPage));
        sizeRow->addWidget(m_height);
        sizeRow->addStretch(1);
        form->addRow(QStringLiteral("Resolution"), sizeRow);

        const QJsonObject rate = projectProfile.value(QStringLiteral("frame_rate")).toObject();
        m_fpsNum = new QSpinBox(projectPage);
        m_fpsNum->setObjectName(QStringLiteral("settingsProjectFpsNum"));
        m_fpsNum->setRange(1, 100000);
        m_fpsNum->setValue(rate.value(QStringLiteral("num")).toInt(25));
        m_fpsDen = new QSpinBox(projectPage);
        m_fpsDen->setObjectName(QStringLiteral("settingsProjectFpsDen"));
        m_fpsDen->setRange(1, 1001);
        m_fpsDen->setValue(rate.value(QStringLiteral("den")).toInt(1));
        auto *fpsRow = new QHBoxLayout();
        fpsRow->addWidget(m_fpsNum);
        fpsRow->addWidget(new QLabel(QStringLiteral("/"), projectPage));
        fpsRow->addWidget(m_fpsDen);
        fpsRow->addWidget(new QLabel(QStringLiteral("fps"), projectPage));
        fpsRow->addStretch(1);
        form->addRow(QStringLiteral("Frame rate"), fpsRow);

        m_progressive = new QCheckBox(QStringLiteral("Progressive scan"), projectPage);
        m_progressive->setObjectName(QStringLiteral("settingsProjectProgressive"));
        m_progressive->setChecked(projectProfile.value(QStringLiteral("progressive")).toBool(true));
        form->addRow(QStringLiteral("Scan"), m_progressive);

        m_aspect = new QLabel(projectPage);
        m_aspect->setObjectName(QStringLiteral("settingsProjectAspect"));
        form->addRow(QStringLiteral("Display aspect"), m_aspect);

        m_colorspace = new QSpinBox(projectPage);
        m_colorspace->setObjectName(QStringLiteral("settingsProjectColorspace"));
        m_colorspace->setRange(0, 10000);
        m_colorspace->setValue(projectProfile.value(QStringLiteral("colorspace")).toInt(709));
        form->addRow(QStringLiteral("MLT colours (e.g. 709)"), m_colorspace);

        projectLayout->addLayout(form);

        auto *hint = new QLabel(
            QStringLiteral("Changing the profile is a typed `set_profile` edit: it is undoable and recorded in history."),
            projectPage);
        hint->setObjectName(QStringLiteral("hint"));
        hint->setWordWrap(true);
        projectLayout->addWidget(hint);

        auto refreshAspect = [this] {
            const int g = gcdInt(qMax(1, m_width->value()), qMax(1, m_height->value()));
            m_aspect->setText(QStringLiteral("%1:%2")
                                  .arg(qMax(1, m_width->value()) / g)
                                  .arg(qMax(1, m_height->value()) / g));
        };
        connect(m_width, QOverload<int>::of(&QSpinBox::valueChanged), this, [this, refreshAspect](int) {
            m_preset->setCurrentIndex(0);
            refreshAspect();
        });
        connect(m_height, QOverload<int>::of(&QSpinBox::valueChanged), this, [this, refreshAspect](int) {
            m_preset->setCurrentIndex(0);
            refreshAspect();
        });
        connect(m_fpsNum, QOverload<int>::of(&QSpinBox::valueChanged), this, [this](int) {
            m_preset->setCurrentIndex(0);
        });
        connect(m_preset, QOverload<int>::of(&QComboBox::currentIndexChanged), this,
                &SettingsDialog::applyPreset);
        refreshAspect();
    } else {
        projectLayout->addStretch(1);
    }

    // ---- Appearance --------------------------------------------------------
    QVBoxLayout *appearanceLayout = nullptr;
    QWidget *appearancePage = makePage(QStringLiteral("settingsPageAppearance"), &appearanceLayout);
    addSectionLabel(appearanceLayout, appearancePage, QStringLiteral("THEME"));

    auto *themeForm = makeForm();
    m_theme = new QComboBox(appearancePage);
    m_theme->setObjectName(QStringLiteral("settingsTheme"));
    m_theme->setAccessibleName(QStringLiteral("Application theme"));
    m_theme->addItem(QStringLiteral("System"), QStringLiteral("system"));
    m_theme->addItem(QStringLiteral("Dark"), QStringLiteral("dark"));
    m_theme->addItem(QStringLiteral("Light"), QStringLiteral("light"));
    const int themeIndex = m_theme->findData(themePreference);
    m_theme->setCurrentIndex(themeIndex >= 0 ? themeIndex : 0);
    themeForm->addRow(QStringLiteral("Application theme"), m_theme);
    appearanceLayout->addLayout(themeForm);

    auto *themeHint = new QLabel(
        QStringLiteral("System follows the Windows light or dark mode. Dark and Light override it "
                       "in the launcher and the editor."),
        appearancePage);
    themeHint->setObjectName(QStringLiteral("hint"));
    themeHint->setWordWrap(true);
    appearanceLayout->addWidget(themeHint);

    addSectionLabel(appearanceLayout, appearancePage, QStringLiteral("DENSITY"));

    auto *densityForm = makeForm();
    m_density = new QComboBox(appearancePage);
    m_density->setObjectName(QStringLiteral("settingsDensity"));
    m_density->setAccessibleName(QStringLiteral("Interface density"));
    m_density->addItem(QStringLiteral("Comfortable"), QStringLiteral("comfortable"));
    m_density->addItem(QStringLiteral("Compact"), QStringLiteral("compact"));
    const int densityIndex = m_density->findData(densityPreference);
    m_density->setCurrentIndex(densityIndex >= 0 ? densityIndex : 0);
    densityForm->addRow(QStringLiteral("Interface density"), m_density);
    appearanceLayout->addLayout(densityForm);

    auto *densityHint = new QLabel(
        QStringLiteral("Compact shortens timeline rows and tightens toolbar padding and panel "
                       "margins for laptop screens."),
        appearancePage);
    densityHint->setObjectName(QStringLiteral("hint"));
    densityHint->setWordWrap(true);
    appearanceLayout->addWidget(densityHint);
    appearanceLayout->addStretch(1);

    m_confirmBar = new QFrame(this);
    m_confirmBar->setObjectName(QStringLiteral("settingsResetConfirm"));
    m_confirmBar->setVisible(false);
    auto *confirmLayout = new QHBoxLayout(m_confirmBar);
    confirmLayout->setContentsMargins(10, 6, 8, 6);
    confirmLayout->setSpacing(8);
    m_confirmLabel = new QLabel(m_confirmBar);
    m_confirmLabel->setObjectName(QStringLiteral("settingsResetConfirmLabel"));
    m_confirmLabel->setWordWrap(true);
    auto *confirmCancel = new QPushButton(QStringLiteral("Cancel"), m_confirmBar);
    confirmCancel->setObjectName(QStringLiteral("settingsResetConfirmCancel"));
    auto *confirmReset = new QPushButton(QStringLiteral("Reset"), m_confirmBar);
    confirmReset->setObjectName(QStringLiteral("settingsResetConfirmYes"));
    confirmLayout->addWidget(m_confirmLabel, 1);
    confirmLayout->addWidget(confirmCancel);
    confirmLayout->addWidget(confirmReset);
    layout->addWidget(m_confirmBar);

    m_error = new QLabel(this);
    m_error->setObjectName(QStringLiteral("launcherDialogError"));
    m_error->setWordWrap(true);
    m_error->hide();
    layout->addWidget(m_error);

    layout->addWidget(settingsDivider(this, QStringLiteral("settingsFooterDivider")));

    auto *buttons = new QHBoxLayout();
    buttons->setContentsMargins(0, 2, 0, 0);
    auto *resetCategoryButton = new QPushButton(QStringLiteral("Reset Category"), this);
    resetCategoryButton->setObjectName(QStringLiteral("settingsResetCategory"));
    resetCategoryButton->setToolTip(QStringLiteral("Restore this category's fields to their defaults"));
    auto *resetAllButton = new QPushButton(QStringLiteral("Reset All"), this);
    resetAllButton->setObjectName(QStringLiteral("settingsResetAll"));
    resetAllButton->setToolTip(QStringLiteral("Restore every field on every page to its default"));
    buttons->addWidget(resetCategoryButton);
    buttons->addWidget(resetAllButton);
    buttons->addStretch(1);
    auto *cancel = new QPushButton(QStringLiteral("Cancel"), this);
    cancel->setObjectName(QStringLiteral("settingsCancel"));
    auto *save = new QPushButton(QStringLiteral("Save Settings"), this);
    save->setObjectName(QStringLiteral("settingsSave"));
    Icons::setButtonIcon(save, QStringLiteral("check"), 16, true, Theme::onAccentColor());
    save->setDefault(true);
    connect(cancel, &QPushButton::clicked, this, &QDialog::reject);
    connect(save, &QPushButton::clicked, this, &SettingsDialog::accept);
    connect(resetCategoryButton, &QPushButton::clicked, this, [this] { requestReset(false); });
    connect(resetAllButton, &QPushButton::clicked, this, [this] { requestReset(true); });
    connect(confirmCancel, &QPushButton::clicked, this, [this] {
        if (m_confirmBar) {
            m_confirmBar->hide();
        }
        clearError();
    });
    connect(confirmReset, &QPushButton::clicked, this, [this] {
        if (m_confirmBar) {
            m_confirmBar->hide();
        }
        if (m_resetAllPending) {
            resetAll();
        } else {
            resetCategory();
        }
        clearError();
    });
    buttons->addWidget(cancel);
    buttons->addWidget(save);
    layout->addLayout(buttons);

    connect(m_search, &QLineEdit::textChanged, this, [this](const QString &text) {
        applySearch(text);
    });
    connect(m_categories, &QButtonGroup::idClicked, this, [this](int id) {
        m_pages->setCurrentIndex(id);
        clearError();
    });
    generalButton->setChecked(true);
    m_pages->setCurrentIndex(0);

    // Collect searchable form rows from every page. A row is the label plus
    // the field widget or field layout; category names and standalone
    // checkboxes are searchable too.
    for (int cat = 0; cat < m_pages->count(); ++cat) {
        auto *scroll = qobject_cast<QScrollArea *>(m_pages->widget(cat));
        QWidget *page = scroll ? scroll->widget() : m_pages->widget(cat);
        if (!page) {
            continue;
        }
        const QList<QFormLayout *> forms = page->findChildren<QFormLayout *>();
        for (QFormLayout *form : forms) {
            for (int rowIndex = 0; rowIndex < form->rowCount(); ++rowIndex) {
                FilterRow row;
                row.category = cat;
                QStringList texts;
                if (QLayoutItem *labelItem = form->itemAt(rowIndex, QFormLayout::LabelRole)) {
                    if (QWidget *label = labelItem->widget()) {
                        row.widgets.append(label);
                        texts << settingsWidgetSearchText(label);
                    }
                }
                if (QLayoutItem *fieldItem = form->itemAt(rowIndex, QFormLayout::FieldRole)) {
                    QVector<QWidget *> fieldWidgets;
                    if (QWidget *widget = fieldItem->widget()) {
                        fieldWidgets.append(widget);
                    } else if (QLayout *layout = fieldItem->layout()) {
                        collectSettingsLayoutWidgets(layout, &fieldWidgets);
                    }
                    for (QWidget *widget : fieldWidgets) {
                        row.widgets.append(widget);
                        texts << settingsWidgetSearchText(widget);
                    }
                }
                if (!row.widgets.isEmpty()) {
                    row.text = texts.join(QLatin1Char(' '));
                    m_filterRows.append(row);
                }
            }
        }
    }
    const auto addStandaloneRow = [this](QWidget *widget, int category) {
        if (!widget) {
            return;
        }
        FilterRow row;
        row.category = category;
        row.widgets.append(widget);
        row.text = settingsWidgetSearchText(widget);
        m_filterRows.append(row);
    };
    addStandaloneRow(m_skip, 0);
    addStandaloneRow(m_openLast, 0);
    applySearch(QString());
}

void SettingsDialog::selectCategory(int index) {
    if (m_categories) {
        if (QAbstractButton *button = m_categories->button(index)) {
            button->setChecked(true);
        }
    }
    if (m_pages && index >= 0 && index < m_pages->count()) {
        m_pages->setCurrentIndex(index);
    }
}

void SettingsDialog::applySearch(const QString &text) {
    const QString needle = text.trimmed();
    int visibleCategories = 0;
    int firstVisible = -1;
    for (int cat = 0; cat < m_categoryButtons.size(); ++cat) {
        const bool categoryMatches = !needle.isEmpty()
            && m_categoryNames.value(cat).contains(needle, Qt::CaseInsensitive);
        bool anyRowVisible = false;
        for (FilterRow &row : m_filterRows) {
            if (row.category != cat) {
                continue;
            }
            const bool show = needle.isEmpty() || categoryMatches
                || row.text.contains(needle, Qt::CaseInsensitive);
            for (QWidget *widget : row.widgets) {
                if (widget) {
                    widget->setVisible(show);
                }
            }
            anyRowVisible = anyRowVisible || show;
        }
        const bool showCategory = needle.isEmpty() || categoryMatches || anyRowVisible;
        if (QPushButton *button = m_categoryButtons.value(cat)) {
            button->setVisible(showCategory);
        }
        if (showCategory) {
            ++visibleCategories;
            if (firstVisible < 0) {
                firstVisible = cat;
            }
        }
    }
    if (m_noResults) {
        if (visibleCategories == 0) {
            m_noResults->setText(
                QStringLiteral("No settings match \"%1\"").arg(needle));
        }
        m_noResults->setVisible(visibleCategories == 0);
    }
    if (m_pages) {
        m_pages->setVisible(visibleCategories > 0);
    }
    if (visibleCategories > 0) {
        const int current = m_pages->currentIndex();
        QPushButton *currentButton = m_categoryButtons.value(current);
        if (!currentButton || currentButton->isHidden()) {
            selectCategory(firstVisible);
        }
    }
}

void SettingsDialog::applyPreset(int index) {
    if (index <= 0 || index >= static_cast<int>(sizeof(kPresets) / sizeof(kPresets[0]))) {
        return;
    }
    const ProfilePreset &preset = kPresets[index];
    m_width->setValue(preset.width);
    m_height->setValue(preset.height);
    m_fpsNum->setValue(preset.num);
    m_fpsDen->setValue(preset.den);
    m_preset->setCurrentIndex(index);
}

QJsonObject SettingsDialog::profile() const {
    if (!m_width || !m_height || !m_fpsNum || !m_fpsDen || !m_progressive || !m_colorspace) {
        return m_base;
    }
    QJsonObject out = m_base;
    const int width = m_width->value();
    const int height = m_height->value();
    const int g = gcdInt(qMax(1, width), qMax(1, height));
    out.insert(QStringLiteral("width"), width);
    out.insert(QStringLiteral("height"), height);
    out.insert(QStringLiteral("frame_rate"),
               QJsonObject{{QStringLiteral("num"), m_fpsNum->value()},
                           {QStringLiteral("den"), m_fpsDen->value()}});
    out.insert(QStringLiteral("progressive"), m_progressive->isChecked());
    if (!out.contains(QStringLiteral("sample_aspect_num"))) {
        out.insert(QStringLiteral("sample_aspect_num"), 1);
        out.insert(QStringLiteral("sample_aspect_den"), 1);
    }
    out.insert(QStringLiteral("display_aspect_num"), qMax(1, width) / g);
    out.insert(QStringLiteral("display_aspect_den"), qMax(1, height) / g);
    out.insert(QStringLiteral("colorspace"), m_colorspace->value());
    out.insert(QStringLiteral("description"),
               QStringLiteral("%1x%2 @ %3/%4 fps").arg(width).arg(height).arg(m_fpsNum->value()).arg(m_fpsDen->value()));
    return out;
}

QString SettingsDialog::widevideoPath() const {
    return m_widevideo ? m_widevideo->text().trimmed() : QString();
}

void SettingsDialog::setResolution(int width, int height) {
    if (m_width) {
        m_width->setValue(width);
    }
    if (m_height) {
        m_height->setValue(height);
    }
}
void SettingsDialog::setFps(int num, int den) {
    if (m_fpsNum) {
        m_fpsNum->setValue(num);
    }
    if (m_fpsDen) {
        m_fpsDen->setValue(den);
    }
}
void SettingsDialog::setProgressive(bool progressive) {
    if (m_progressive) {
        m_progressive->setChecked(progressive);
    }
}
void SettingsDialog::setColorspace(int colorspace) {
    if (m_colorspace) {
        m_colorspace->setValue(colorspace);
    }
}
void SettingsDialog::setDarkTheme(bool dark) {
    setThemePreference(dark ? QStringLiteral("dark") : QStringLiteral("light"));
}
bool SettingsDialog::darkTheme() const {
    return Theme::resolveDark(themePreference());
}
QString SettingsDialog::themePreference() const {
    return m_theme ? m_theme->currentData().toString() : QStringLiteral("system");
}
void SettingsDialog::setThemePreference(const QString &preference) {
    if (!m_theme) {
        return;
    }
    const int index = m_theme->findData(preference.trimmed().toLower());
    if (index >= 0) {
        m_theme->setCurrentIndex(index);
    }
}
QString SettingsDialog::density() const {
    return m_density ? m_density->currentData().toString() : QStringLiteral("comfortable");
}
void SettingsDialog::setDensity(const QString &density) {
    if (!m_density) {
        return;
    }
    const int index = m_density->findData(density.trimmed().toLower());
    if (index >= 0) {
        m_density->setCurrentIndex(index);
    }
}
void SettingsDialog::setSearchText(const QString &text) {
    if (m_search) {
        m_search->setText(text);
    }
}
int SettingsDialog::visibleCategoryCount() const {
    int count = 0;
    for (const QPushButton *button : m_categoryButtons) {
        if (button && !button->isHidden()) {
            ++count;
        }
    }
    return count;
}
int SettingsDialog::visibleRowCount() const {
    int count = 0;
    for (const FilterRow &row : m_filterRows) {
        if (row.category < 0 || row.category >= m_categoryButtons.size()) {
            continue;
        }
        const QPushButton *button = m_categoryButtons.at(row.category);
        const QWidget *first = row.widgets.isEmpty() ? nullptr : row.widgets.first();
        if (button && !button->isHidden() && first && !first->isHidden()) {
            ++count;
        }
    }
    return count;
}

void SettingsDialog::resetCategoryIndex(int index) {
    if (index == 0) {
        if (m_defaultDir) {
            m_defaultDir->setText(QDir::cleanPath(defaultSettingsProjectDir()));
        }
        if (m_widevideo) {
            m_widevideo->setText(m_defaultWidevideo);
        }
        if (m_skip) {
            m_skip->setChecked(false);
        }
        if (m_openLast) {
            m_openLast->setChecked(false);
        }
    } else if (index == 1) {
        if (m_defaultProfile) {
            m_defaultProfile->setProfile(
                LauncherProfile{QStringLiteral("16:9"), 1920, 1080, 25});
        }
        if (m_hasProject && m_width && m_height && m_fpsNum && m_fpsDen) {
            const int width = m_base.value(QStringLiteral("width")).toInt(1920);
            const int height = m_base.value(QStringLiteral("height")).toInt(1080);
            const QJsonObject rate = m_base.value(QStringLiteral("frame_rate")).toObject();
            if (m_preset) {
                m_preset->setCurrentIndex(0);
            }
            m_width->setValue(width);
            m_height->setValue(height);
            m_fpsNum->setValue(rate.value(QStringLiteral("num")).toInt(25));
            m_fpsDen->setValue(rate.value(QStringLiteral("den")).toInt(1));
            if (m_progressive) {
                m_progressive->setChecked(m_base.value(QStringLiteral("progressive")).toBool(true));
            }
            if (m_colorspace) {
                m_colorspace->setValue(m_base.value(QStringLiteral("colorspace")).toInt(709));
            }
            if (m_aspect) {
                const int g = gcdInt(qMax(1, width), qMax(1, height));
                m_aspect->setText(QStringLiteral("%1:%2").arg(qMax(1, width) / g).arg(qMax(1, height) / g));
            }
        }
    } else if (index == 2) {
        if (m_theme) {
            const int themeIndex = m_theme->findData(QStringLiteral("system"));
            m_theme->setCurrentIndex(themeIndex >= 0 ? themeIndex : 0);
        }
        if (m_density) {
            const int densityIndex = m_density->findData(QStringLiteral("comfortable"));
            m_density->setCurrentIndex(densityIndex >= 0 ? densityIndex : 0);
        }
    }
}

void SettingsDialog::resetCategory() {
    const int current = m_pages ? m_pages->currentIndex() : 0;
    resetCategoryIndex(current);
    applySearch(m_search ? m_search->text() : QString());
    selectCategory(current);
}

void SettingsDialog::resetAll() {
    for (int index = 0; index < 3; ++index) {
        resetCategoryIndex(index);
    }
    applySearch(m_search ? m_search->text() : QString());
}

void SettingsDialog::requestReset(bool all) {
    if (!m_confirmBar || !m_confirmLabel) {
        if (all) {
            resetAll();
        } else {
            resetCategory();
        }
        return;
    }
    m_resetAllPending = all;
    const int current = m_pages ? m_pages->currentIndex() : 0;
    if (all) {
        m_confirmLabel->setText(
            QStringLiteral("Reset every setting on all pages to its default? Changes apply when you save."));
    } else {
        m_confirmLabel->setText(
            QStringLiteral("Reset the %1 settings to their defaults? Changes apply when you save.")
                .arg(m_categoryNames.value(current, QStringLiteral("current"))));
    }
    m_confirmBar->setVisible(true);
}

void SettingsDialog::setError(const QString &message) {
    if (m_error) {
        m_error->setText(message);
        m_error->setVisible(true);
    }
}

void SettingsDialog::clearError() {
    if (m_error) {
        m_error->clear();
        m_error->hide();
    }
}

void SettingsDialog::accept() {
    const QString dir = m_defaultDir->text().trimmed();
    if (dir.isEmpty()) {
        selectCategory(0);
        setError(QStringLiteral("Choose a default project folder."));
        m_defaultDir->setFocus();
        return;
    }
    const QString absoluteDir = QDir::cleanPath(QDir(dir).absolutePath());
    if (!QDir().mkpath(absoluteDir)) {
        selectCategory(0);
        setError(QStringLiteral("Cannot create the default project folder: %1")
                     .arg(QDir::toNativeSeparators(absoluteDir)));
        m_defaultDir->setFocus();
        return;
    }
    const QString exe = m_widevideo->text().trimmed();
    if (exe.isEmpty()) {
        selectCategory(0);
        setError(QStringLiteral("Choose the widevideo executable."));
        m_widevideo->setFocus();
        return;
    }
    const QString themeValue = themePreference();
    const QString densityValue = density();
    const LauncherProfile chosen = m_defaultProfile->profile();
    QSettings settings;
    settings.setValue(QStringLiteral("launcher/defaultDir"), absoluteDir);
    settings.setValue(QStringLiteral("launcher/defaultTemplate"),
                      Launcher::templateIdForProfile(chosen));
    settings.setValue(QStringLiteral("launcher/defaultAspect"), chosen.aspectRatio);
    settings.setValue(QStringLiteral("launcher/defaultWidth"), chosen.width);
    settings.setValue(QStringLiteral("launcher/defaultHeight"), chosen.height);
    settings.setValue(QStringLiteral("launcher/defaultFps"), chosen.fps);
    settings.setValue(QStringLiteral("launcher/defaultFpsDen"), chosen.fpsDen > 0 ? chosen.fpsDen : 1);
    settings.setValue(QStringLiteral("ui/theme"), themeValue);
    settings.setValue(QStringLiteral("ui/density"), densityValue);
    settings.setValue(QStringLiteral("launcher/widevideoExe"), QDir::cleanPath(exe));
    settings.setValue(QStringLiteral("launcher/skip"), m_skip->isChecked());
    settings.setValue(QStringLiteral("launcher/openLast"), m_openLast->isChecked());
    settings.sync();
    if (auto *app = qobject_cast<QApplication *>(QCoreApplication::instance())) {
        Theme::applyPreference(*app, themeValue, densityValue == QStringLiteral("compact"));
    }
    QDialog::accept();
}

// ---------------------------------------------------------------------------
// CommandPaletteDialog

CommandPaletteDialog::CommandPaletteDialog(const QVector<CommandEntry> &commands, QWidget *parent)
    : FramelessDialog(parent),
      m_commands(commands) {
    setWindowTitle(QStringLiteral("Command Palette"));
    setMinimumSize(520, 420);
    auto *layout = new QVBoxLayout(this);
    layout->setContentsMargins(14, 14, 14, 14);
    layout->setSpacing(8);

    m_filter = new QLineEdit(this);
    m_filter->setPlaceholderText(QStringLiteral("Type a command…"));
    layout->addWidget(m_filter);

    m_list = new QListWidget(this);
    layout->addWidget(m_list, 1);

    auto *hint = new QLabel(QStringLiteral("Enter runs the selected command  ·  Esc closes"), this);
    hint->setObjectName(QStringLiteral("hint"));
    layout->addWidget(hint);

    connect(m_filter, &QLineEdit::textChanged, this, [this](const QString &) { refill(); });
    connect(m_filter, &QLineEdit::returnPressed, this, [this] { triggerSelected(); });
    connect(m_list, &QListWidget::itemActivated, this, [this](QListWidgetItem *) {
        accept();
    });
    refill();
}

void CommandPaletteDialog::refill() {
    const QString needle = m_filter->text().trimmed();
    m_list->clear();
    QVector<const CommandEntry *> ordered;
    ordered.reserve(m_commands.size());
    for (const CommandEntry &command : m_commands) {
        if (command.action && command.action->isEnabled()) {
            ordered.append(&command);
        }
    }
    if (needle.isEmpty() && !m_recent.isEmpty()) {
        // Recently run commands float to the top so Enter repeats the last one.
        QVector<const CommandEntry *> sorted;
        for (const QString &id : m_recent) {
            for (const CommandEntry *command : ordered) {
                if (command->id == id && !sorted.contains(command)) {
                    sorted.append(command);
                }
            }
        }
        for (const CommandEntry *command : ordered) {
            if (!sorted.contains(command)) {
                sorted.append(command);
            }
        }
        ordered = sorted;
    }
    for (const CommandEntry *command : ordered) {
        const QString haystack = command->title + QLatin1Char(' ') + command->id;
        if (!needle.isEmpty() && !haystack.contains(needle, Qt::CaseInsensitive)) {
            continue;
        }
        const QKeySequence current = command->action->shortcut();
        const QString shortcut = current.toString(QKeySequence::NativeText);
        auto *item = new QListWidgetItem(
            shortcut.isEmpty() ? command->title
                               : QStringLiteral("%1    %2").arg(command->title, shortcut),
            m_list);
        item->setData(Qt::UserRole, command->id);
    }
    if (m_list->count() > 0) {
        m_list->setCurrentRow(0);
    }
}

int CommandPaletteDialog::visibleCount() const {
    return m_list->count();
}

void CommandPaletteDialog::setFilter(const QString &text) {
    m_filter->setText(text);
}

void CommandPaletteDialog::setRecentIds(const QStringList &ids) {
    m_recent = ids;
    refill();
}

QString CommandPaletteDialog::selectedId() const {
    const QListWidgetItem *item = m_list->currentItem();
    return item ? item->data(Qt::UserRole).toString() : QString();
}

QAction *CommandPaletteDialog::selectedAction() const {
    const QString id = selectedId();
    for (const CommandEntry &command : m_commands) {
        if (command.id == id) {
            return command.action;
        }
    }
    return nullptr;
}

void CommandPaletteDialog::triggerSelected() {
    if (selectedAction()) {
        accept();
    }
}

// ---------------------------------------------------------------------------
// ShortcutsDialog

ShortcutsDialog::ShortcutsDialog(const QVector<CommandEntry> &commands, QWidget *parent)
    : FramelessDialog(parent) {
    setWindowTitle(QStringLiteral("Keyboard Shortcuts"));
    setMinimumSize(560, 520);
    auto *layout = new QVBoxLayout(this);
    layout->setContentsMargins(16, 16, 16, 16);
    layout->setSpacing(10);

    auto *heading = new QLabel(QStringLiteral("Rebind a command, then press Save"), this);
    heading->setObjectName(QStringLiteral("hint"));
    layout->addWidget(heading);

    m_list = new QListWidget(this);
    layout->addWidget(m_list, 1);

    for (const CommandEntry &command : commands) {
        if (!command.action) {
            continue;
        }
        auto *item = new QListWidgetItem(command.title, m_list);
        item->setData(Qt::UserRole, command.id);
        auto *edit = new QKeySequenceEdit(command.action->shortcut(), m_list);
        edit->setMaximumSequenceLength(2);
        m_list->setItemWidget(item, edit);
        item->setSizeHint(QSize(0, 34));
        m_rows.append(Row{command.id, command.action->shortcut(), edit});
    }

    auto *buttons = new QHBoxLayout();
    auto *reset = new QPushButton(QStringLiteral("Reset All"), this);
    auto *cancel = new QPushButton(QStringLiteral("Cancel"), this);
    auto *save = new QPushButton(QStringLiteral("Save"), this);
    save->setObjectName(QStringLiteral("primaryButton"));
    save->setDefault(true);
    buttons->addWidget(reset);
    buttons->addStretch(1);
    buttons->addWidget(cancel);
    buttons->addWidget(save);
    layout->addLayout(buttons);

    connect(reset, &QPushButton::clicked, this, [this] {
        for (const Row &row : m_rows) {
            row.edit->setKeySequence(row.original);
        }
    });
    connect(cancel, &QPushButton::clicked, this, &QDialog::reject);
    connect(save, &QPushButton::clicked, this, &QDialog::accept);
}

QHash<QString, QString> ShortcutsDialog::overrides() const {
    QHash<QString, QString> out;
    for (const Row &row : m_rows) {
        const QKeySequence current = row.edit->keySequence();
        if (current != row.original) {
            out.insert(row.id, current.toString(QKeySequence::PortableText));
        }
    }
    return out;
}

void ShortcutsDialog::setSequence(const QString &id, const QKeySequence &sequence) {
    for (const Row &row : m_rows) {
        if (row.id == id) {
            row.edit->setKeySequence(sequence);
        }
    }
}

QKeySequence ShortcutsDialog::sequenceFor(const QString &id) const {
    for (const Row &row : m_rows) {
        if (row.id == id) {
            return row.edit->keySequence();
        }
    }
    return QKeySequence();
}
