#include "theme.h"

#include <QApplication>
#include <QDir>
#include <QFont>
#include <QFontDatabase>
#include <QGuiApplication>
#include <QPalette>
#include <QSettings>
#include <QStandardPaths>
#include <QStyleFactory>
#include <QStyleHints>

#include <algorithm>
#include <cmath>

namespace {

bool g_dark = true;
bool g_compact = false;

// Apple's desktop faces ship as standalone files and are not part of a stock
// Windows install. Some machines have them in a Windows font folder without
// the registry entry that makes a font selectable, so load any matching files
// into this process before the families are looked up. Nothing is bundled or
// installed; systems without the files simply fall back below.
void loadAppleFonts() {
    static bool loaded = false;
    if (loaded) {
        return;
    }
    loaded = true;
    const QString windir = QString::fromLocal8Bit(qgetenv("WINDIR"));
    const QString systemFonts = QDir(windir.isEmpty() ? QStringLiteral("C:/Windows") : windir)
                                    .filePath(QStringLiteral("Fonts"));
    const QString userFonts = QStandardPaths::writableLocation(QStandardPaths::FontsLocation);
    const QStringList dirs = userFonts.isEmpty() || userFonts == systemFonts
        ? QStringList{systemFonts}
        : QStringList{systemFonts, userFonts};
    const QStringList filters{
        QStringLiteral("sfpro*.otf"), QStringLiteral("sfpro*.ttf"),
        QStringLiteral("sf-pro*.otf"), QStringLiteral("sf-pro*.ttf"),
        QStringLiteral("sfui*.otf"), QStringLiteral("sfui*.ttf"),
        QStringLiteral("sf-ui*.otf"), QStringLiteral("sf-ui*.ttf"),
        QStringLiteral("sfmono*.otf"), QStringLiteral("sfmono*.ttf"),
        QStringLiteral("sf-mono*.otf"), QStringLiteral("sf-mono*.ttf"),
    };
    for (const QString &path : dirs) {
        const QDir dir(path);
        const QStringList files = dir.entryList(filters, QDir::Files);
        for (const QString &file : files) {
            QFontDatabase::addApplicationFont(dir.filePath(file));
        }
    }
}

QString firstInstalledFamily(const QStringList &candidates, const QString &fallback) {
    const QStringList families = QFontDatabase::families();
    for (const QString &candidate : candidates) {
        for (const QString &family : families) {
            if (family.compare(candidate, Qt::CaseInsensitive) == 0) {
                return family;
            }
        }
    }
    return fallback;
}

// Final Cut Pro-inspired dark palette: near-black main surfaces, a secondary
// graphite chrome and panel layer, vivid system blue accent for selection and
// controls, and role colours for timeline media (blue video, green audio,
// pink-purple titles, amber and red status). The viewer stays near-black so
// clips and previews carry the image.
const Theme::Colors kDark = {
    QColor(0x1c, 0x1c, 0x1e), // windowBg (main chrome, dock titles, transport)
    QColor(0x14, 0x14, 0x16), // panelBg (secondary workspace surface)
    QColor(0x20, 0x20, 0x23), // panelAlt (raised menus, popovers)
    QColor(0x19, 0x19, 0x1b), // rowEven
    QColor(0x1f, 0x1f, 0x22), // rowOdd
    QColor(0x26, 0x26, 0x2a), // headerBg
    QColor(0x17, 0x38, 0x5c), // headerActive
    QColor(0x3a, 0x3a, 0x3e), // line
    QColor(0xf5, 0xf5, 0xf7), // text
    QColor(0xc4, 0xc4, 0xcc), // textDim (>= 4.5:1 on every text surface)
    QColor(0xa6, 0xa6, 0xae), // textFaint (>= 4.5:1 on every text surface)
    QColor(0x0a, 0x84, 0xff), // accent (system blue)
    QColor(0x15, 0x3a, 0x5e), // accentSoft
    QColor(0x2f, 0x81, 0xf7), // video (role blue)
    QColor(0x30, 0xa4, 0x6c), // audio (role green)
    QColor(0xff, 0x9f, 0x0a), // amber
    QColor(0xff, 0x45, 0x3a), // red
    QColor(0x30, 0xd1, 0x58), // green
    QColor(0xbf, 0x5a, 0xf2), // purple (role titles)
    QColor(0x10, 0x10, 0x12), // rulerBg
    QColor(0x18, 0x18, 0x1a), // trackBg
    QColor(0x2c, 0x2c, 0x30), // chipBg
    QColor(0x48, 0x48, 0x4d), // chipBorder
    QColor(0x0d, 0x0d, 0x0f), // inputBg
    QColor(0x2e, 0x2e, 0x33), // hoverBg
    QColor(0x08, 0x08, 0x0a), // viewerBg
    QColor(0x1e, 0x1e, 0x21), // cardBg
};

// Final Cut Pro-inspired light palette: soft grey main chrome, white secondary
// panels, a deeper system blue accent that stays readable on white, and the
// same media role hues adjusted for daylight contrast.
const Theme::Colors kLight = {
    QColor(0xe9, 0xe9, 0xed), // windowBg
    QColor(0xf7, 0xf7, 0xf9), // panelBg
    QColor(0xec, 0xec, 0xef), // panelAlt
    QColor(0xff, 0xff, 0xff), // rowEven
    QColor(0xf4, 0xf4, 0xf6), // rowOdd
    QColor(0xe9, 0xe9, 0xed), // headerBg
    QColor(0xd4, 0xe4, 0xfa), // headerActive
    QColor(0xd0, 0xd0, 0xd6), // line
    QColor(0x1c, 0x1c, 0x1e), // text
    QColor(0x48, 0x48, 0x4a), // textDim
    QColor(0x63, 0x63, 0x66), // textFaint (>= 4.5:1 on every text surface)
    QColor(0x00, 0x5f, 0xc7), // accent (>= 4.5:1 as text on all light surfaces)
    QColor(0xd4, 0xe4, 0xfa), // accentSoft
    QColor(0x1f, 0x6f, 0xd1), // video (role blue)
    QColor(0x1b, 0x8a, 0x5a), // audio (role green)
    QColor(0xb2, 0x5e, 0x00), // amber
    QColor(0xd7, 0x00, 0x15), // red
    QColor(0x24, 0x8a, 0x3d), // green
    QColor(0x89, 0x44, 0xab), // purple (role titles)
    QColor(0xe6, 0xe6, 0xea), // rulerBg
    QColor(0xf1, 0xf1, 0xf4), // trackBg
    QColor(0xe2, 0xe2, 0xe6), // chipBg
    QColor(0xb8, 0xb8, 0xc0), // chipBorder
    QColor(0xff, 0xff, 0xff), // inputBg
    QColor(0xdd, 0xe7, 0xf7), // hoverBg
    QColor(0x10, 0x10, 0x12), // viewerBg
    QColor(0xff, 0xff, 0xff), // cardBg
};

QString buildStyleSheet(const Theme::Colors &c, bool dark, bool compact) {
    const QString bg = c.panelBg.name();
    const QString alt = c.panelAlt.name();
    const QString win = c.windowBg.name();
    const QString line = c.line.name();
    const QString text = c.text.name();
    const QString dim = c.textDim.name();
    const QString accent = c.accent.name();
    const QString input = c.inputBg.name();
    const QString hover = c.hoverBg.name();
    const QString card = c.cardBg.name();
    // Text/icon colour that sits on top of the accent fill: white in both
    // themes so blue buttons read the same everywhere.
    const QString onAccent = Theme::onAccentColor().name();
    // Hover deepens the accent a little so white ink keeps its contrast.
    const QString accentHover = dark ? QStringLiteral("#0071e3") : QStringLiteral("#004fa8");
    QString sheet = QStringLiteral(R"(
QMainWindow { background: %PANEL%; color: %TEXT%; }
QDialog { background: %WIN%; color: %TEXT%; }
QWidget { color: %TEXT%; font-size: 13px; }
QToolTip {
    background: %PANELALT%; color: %TEXT%; border: 1px solid %CHIPBORDER%;
    border-radius: 6px; padding: 5px 8px; font-size: 12px;
}

/* ---- Menu bar & menus ---- */
QMenuBar { background: transparent; color: %DIM%; padding: 0 2px; border: none; }
QMenuBar::item { padding: 4px 8px; border-radius: 5px; background: transparent; }
QMenuBar::item:selected { background: %HOVER%; color: %TEXT%; }
QMenuBar::item:pressed { background: %ACCENTSOFT%; color: %TEXT%; }
QMenu { background: %PANELALT%; color: %TEXT%; border: 1px solid %CHIPBORDER%; border-radius: 8px; padding: 6px; }
QMenu::item { padding: 6px 28px 6px 12px; border-radius: 6px; }
QMenu::item:selected { background: %ACCENTSOFT%; color: %TEXT%; }
QMenu::item:disabled { color: %FAINT%; }
QMenu::separator { height: 1px; background: %LINE%; margin: 5px 8px; }

/* ---- Top toolbar (inline in the custom title bar) ---- */
QToolBar { background: transparent; border: none; spacing: 1px; padding: 0; }
QToolBar[pill="true"] {
    background: %PILL%; border: none; border-radius: 14px; padding: 2px 4px; spacing: 1px;
}
QToolBar::separator { width: 1px; background: %LINE%; margin: 6px 3px; }
QToolBar QToolButton { min-height: 20px; padding: 2px 3px; border-radius: 7px; }
QToolBar[pill="true"] QToolButton { border-radius: 11px; padding: 0; background: transparent; color: %PILLTEXT%; }
QToolBar[pill="true"] QToolButton:hover { background: %PILLHOVER%; color: %PILLTEXTHOVER%; }
QToolBar[pill="true"] QToolButton:pressed { background: %ACCENT%; color: %ONACCENT%; }
QToolBar[pill="true"] QToolButton:checked { background: %ACCENT%; color: %ONACCENT%; border-radius: 13px; }
QToolBar[corner="true"] { background: transparent; border: none; padding: 0; }
QToolBar[corner="true"] QToolButton {
    background: %ACCENT%; color: %ONACCENT%; border: none; border-radius: 15px; padding: 0;
    min-width: 30px; max-width: 30px; min-height: 30px; max-height: 30px;
}
QToolBar[corner="true"] QToolButton:hover { background: %ACCENTHOVER%; }
QToolBar[corner="true"] QToolButton:pressed { background: %ACCENTHOVER%; }
QWidget#timelineToolsRow { background: %VIEWHEADER%; border-bottom: 1px solid %LINE%; }
QToolBar#timelineToolbar, QToolBar#timelineToolbarRight {
    background: transparent; border: none; padding: 3px 8px; spacing: 2px;
}
QToolBar#timelineToolbar QToolButton, QToolBar#timelineToolbarRight QToolButton {
    background: transparent; border: none; border-radius: 11px; padding: 0;
    min-width: 22px; max-width: 22px; min-height: 22px; max-height: 22px;
}
QToolBar#timelineToolbar QToolButton:hover, QToolBar#timelineToolbarRight QToolButton:hover {
    background: %PILLHOVER%;
}
QToolBar#timelineToolbar QToolButton:pressed, QToolBar#timelineToolbarRight QToolButton:pressed {
    background: %ACCENTSOFT%;
}
QToolBar#timelineToolbar QToolButton:checked, QToolBar#timelineToolbarRight QToolButton:checked {
    background: %ACCENT%; color: %ONACCENT%; border-radius: 11px;
}
QToolBar#timelineToolbar::separator, QToolBar#timelineToolbarRight::separator {
    width: 1px; background: %LINE%; margin: 5px 4px;
}
QToolButton#viewerViewMenu {
    color: %DIM%; background: transparent; border: none; font-size: 11px;
    padding: 5px 6px 5px 8px; margin-right: 4px;
}
QToolButton#viewerViewMenu:hover { color: %TEXT%; background: %HOVER%; border-radius: 5px; }
QMenuBar::item { font-size: 11px; }

/* ---- Status bar ---- */
QStatusBar { background: %WIN%; color: %DIM%; border-top: 1px solid %LINE%; min-height: 22px; }
QStatusBar::item { border: none; }
QStatusBar QLabel { color: %DIM%; padding: 0 8px; font-size: 11px; }

/* ---- Docks ---- */
QDockWidget { color: %DIM%; font-size: 11px; font-weight: 700; }
QDockWidget::title {
    background: %WIN%; padding: 5px 10px; border: none; border-bottom: 1px solid %LINE%;
    text-align: left;
}
QDockWidget > QWidget { background: %PANEL%; }
QSplitter::handle { background: %LINE%; }
QSplitter::handle:horizontal { width: 1px; }
QSplitter::handle:vertical { height: 1px; }
QSplitter::handle:hover { background: %ACCENT%; }

/* ---- Text inputs & combos ---- */
QLineEdit, QSpinBox, QDoubleSpinBox, QPlainTextEdit, QComboBox, QKeySequenceEdit {
    background: %INPUT%; color: %TEXT%; border: 1px solid %LINE%; border-radius: 6px;
    padding: 4px 8px; selection-background-color: %ACCENT%; selection-color: %ONACCENT%;
}
QLineEdit:hover, QSpinBox:hover, QDoubleSpinBox:hover, QPlainTextEdit:hover, QComboBox:hover, QKeySequenceEdit:hover {
    border-color: %CHIPBORDER%;
}
QLineEdit:focus, QSpinBox:focus, QDoubleSpinBox:focus, QPlainTextEdit:focus, QComboBox:focus, QKeySequenceEdit:focus {
    border: 1px solid %ACCENT%; background: %INPUT%;
}
QLineEdit:disabled, QSpinBox:disabled, QDoubleSpinBox:disabled, QPlainTextEdit:disabled, QComboBox:disabled {
    color: %FAINT%; background: transparent;
}
QComboBox { padding-right: 20px; }
QComboBox::drop-down { border: none; width: 22px; }
QComboBox QAbstractItemView {
    background: %PANELALT%; border: 1px solid %CHIPBORDER%; border-radius: 6px; padding: 4px;
    selection-background-color: %ACCENTSOFT%; selection-color: %TEXT%; outline: none;
}
QComboBox QAbstractItemView::item { padding: 5px 8px; border-radius: 5px; min-height: 22px; }

/* ---- Buttons ---- */
QPushButton {
    background: %CARD%; color: %TEXT%; border: 1px solid %LINE%; border-radius: 6px;
    padding: 5px 12px; font-weight: 500;
}
QPushButton:hover { background: %HOVER%; border-color: %ACCENT%; }
QPushButton:pressed { background: %ACCENT%; color: %ONACCENT%; }
QPushButton:focus { border: 1px solid %ACCENT%; }
QPushButton:disabled { color: %FAINT%; border-color: %LINE%; background: transparent; }
QPushButton#primaryButton { background: %ACCENT%; color: %ONACCENT%; border: 1px solid %ACCENT%; font-weight: 600; }
QPushButton#primaryButton:hover { background: %ACCENTHOVER%; border-color: %ACCENTHOVER%; }
QPushButton#primaryButton:focus { border: 2px solid %TEXT%; }
QPushButton#toolButton { padding: 4px 8px; }
QPushButton[iconOnly="true"], QToolButton[iconOnly="true"] {
    padding: 0; background: transparent; border: 1px solid transparent; border-radius: 6px;
}
QPushButton[iconOnly="true"]:hover, QToolButton[iconOnly="true"]:hover { background: %HOVER%; }
QPushButton[iconOnly="true"]:pressed, QToolButton[iconOnly="true"]:pressed { background: %ACCENTSOFT%; }
QPushButton[iconOnly="true"]:checked, QToolButton[iconOnly="true"]:checked {
    background: %ACCENTSOFT%; border-color: %ACCENT%;
}
QToolButton {
    background: transparent; color: %DIM%; border: 1px solid transparent; border-radius: 6px;
    padding: 4px 8px;
}
QToolButton:hover { background: %HOVER%; color: %TEXT%; }
QToolButton:pressed { background: %ACCENT%; color: %ONACCENT%; }
QToolButton:checked { background: %ACCENTSOFT%; color: %TEXT%; border-color: %ACCENT%; }
QToolButton:focus { border: 1px solid %ACCENT%; }
QToolButton:disabled { color: %FAINT%; }
/* Traffic lights are painted by WindowTitleBar; the buttons layered over them
   only supply keyboard focus, accessible names and clicks. */
QToolButton[titleBarLight="true"],
QToolButton[titleBarLight="true"]:hover,
QToolButton[titleBarLight="true"]:pressed,
QToolButton[titleBarLight="true"]:focus {
    background: transparent; border: none; padding: 0; color: transparent;
}

/* ---- List / tree / table views ---- */
QListWidget, QTreeWidget, QTableWidget {
    background: %PANEL%; color: %TEXT%; border: 1px solid %LINE%; border-radius: 8px;
    padding: 4px; alternate-background-color: %ALT%;
}
QListWidget#libraryGrid { background: %PANEL%; border: none; border-radius: 0; padding: 2px; }
QListWidget:focus, QTreeWidget:focus, QTableWidget:focus { border-color: %ACCENT%; }
QListWidget::item, QTreeWidget::item, QTableWidget::item { padding: 6px 8px; border-radius: 6px; }
QListWidget::item:hover, QTreeWidget::item:hover { background: %HOVER%; }
QListWidget::item:selected, QTreeWidget::item:selected, QTableWidget::item:selected {
    background: %ACCENTSOFT%; color: %TEXT%;
}
QListWidget::item:selected:!active, QTreeWidget::item:selected:!active { background: %ACCENTSOFT%; color: %TEXT%; }
QHeaderView::section {
    background: %PANELALT%; color: %DIM%; border: none; border-bottom: 1px solid %LINE%;
    padding: 5px 8px; font-size: 11px; font-weight: 700;
}

/* ---- Tabs ---- */
QTabWidget::pane { border: none; background: %PANEL%; }
QTabBar::tab {
    background: transparent; color: %DIM%; padding: 6px 11px; margin-right: 2px;
    border: none; border-bottom: 2px solid transparent; font-size: 11px; font-weight: 700;
}
QTabBar::tab:hover { color: %TEXT%; background: %HOVER%; border-top-left-radius: 6px; border-top-right-radius: 6px; }
QTabBar::tab:selected { color: %TEXT%; border-bottom: 2px solid %ACCENT%; }
QTabBar::tab:focus { border-bottom: 2px solid %ACCENT%; }

/* ---- Scrollbars ---- */
QScrollBar:vertical { background: transparent; width: 12px; margin: 2px; }
QScrollBar::handle:vertical { background: %CHIPBORDER%; border-radius: 4px; min-height: 28px; margin: 0 2px; }
QScrollBar::handle:vertical:hover { background: %DIM%; }
QScrollBar:horizontal { background: transparent; height: 12px; margin: 2px; }
QScrollBar::handle:horizontal { background: %CHIPBORDER%; border-radius: 4px; min-width: 28px; margin: 2px 0; }
QScrollBar::handle:horizontal:hover { background: %DIM%; }
QScrollBar::add-line, QScrollBar::sub-line { width: 0; height: 0; }
QScrollBar::add-page, QScrollBar::sub-page { background: transparent; }

/* ---- Check boxes & sliders ---- */
QCheckBox { spacing: 7px; color: %TEXT%; }
QCheckBox:disabled { color: %FAINT%; }
QSlider::groove:horizontal { height: 4px; background: %LINE%; border-radius: 2px; }
QSlider::sub-page:horizontal { background: %ACCENT%; border-radius: 2px; }
QSlider::handle:horizontal { background: %TEXT%; width: 13px; height: 13px; margin: -5px 0; border-radius: 6px; border: 1px solid %LINE%; }
QSlider::handle:horizontal:hover { background: %ACCENT%; border-color: %ACCENT%; }

/* ---- Editor-specific labels and surfaces ---- */
QWidget#viewerHeader { background: %VIEWHEADER%; }
QWidget#viewerModeSwitch { background: transparent; }
QToolButton#viewerModeSource, QToolButton#viewerModeProject {
    color: %DIM%; background: transparent; border: 1px solid transparent; border-radius: 6px;
    font-size: 11px; font-weight: 700; letter-spacing: 0.6px; padding: 3px 8px;
}
QToolButton#viewerModeSource:hover, QToolButton#viewerModeProject:hover {
    background: %HOVER%; color: %TEXT%;
}
QToolButton#viewerModeSource:checked, QToolButton#viewerModeProject:checked {
    background: %ACCENTSOFT%; color: %TEXT%; border-color: %ACCENT%;
}
QToolButton#viewerModeSource:focus, QToolButton#viewerModeProject:focus { border-color: %ACCENT%; }
QLabel#viewerMeta { color: %DIM%; font-size: 11px; background: transparent; padding: 6px 8px; }
QLabel#viewerDoc {
    color: %TEXT%; font-size: 12px; font-weight: 600; background: transparent; padding: 6px 8px;
}
QLabel#sectionLabel { color: %DIM%; font-size: 11px; font-weight: 700; letter-spacing: 0.8px; }
QWidget#toolStrip { background: %WIN%; border-top: 1px solid %LINE%; }
QFrame#stripSeparator { background: %LINE%; border: none; }
QWidget#viewerPanel { background: %WIN%; }
/* Focused panel highlight (Ctrl+1..4): a single accent edge around the panel. */
QWidget#libraryPanel[panelFocus="true"], QWidget#viewerPanel[panelFocus="true"],
QWidget#timelineHost[panelFocus="true"], QTabWidget#inspectorTabs[panelFocus="true"] {
    border: 1px solid %ACCENT%;
}
QFrame#panelShortcutOverlay {
    background: %PANELALT%; border: 1px solid %CHIPBORDER%; border-radius: 10px;
}
QLabel#panelShortcutOverlayTitle { font-size: 15px; font-weight: 700; color: %TEXT%; }
QLabel#panelShortcutOverlayList { font-size: 12px; color: %DIM%; }
QFrame#toast {
    background: %PANELALT%; border: 1px solid %CHIPBORDER%; border-radius: 10px;
}
QLabel#toastTitle { font-size: 13px; font-weight: 700; color: %TEXT%; }
QLabel#toastDetail { font-size: 11px; color: %DIM%; }
QWidget#sourceControls { background: %WIN%; border-top: 1px solid %LINE%; }
QWidget#sourceControls QToolButton { padding: 4px 7px; }
QLabel#viewerRange { color: %DIM%; font-size: 11px; }
QLineEdit#timecode {
    font-family: "%MONO%", "Consolas", monospace; font-size: 15px; font-weight: 600;
    padding: 3px 12px; border-radius: 6px; letter-spacing: 1px;
}
QToolButton#playButton {
    background: %ACCENTSOFT%; color: %TEXT%; border: 1px solid %ACCENT%; border-radius: 8px;
    padding: 5px 10px;
}
QToolButton#playButton:hover { background: %ACCENT%; color: %ONACCENT%; }
QToolButton#playButton:pressed { background: %ACCENTHOVER%; color: %ONACCENT%; }
QToolButton#playButton:focus { border: 2px solid %ACCENT%; }
QLabel#recoverySummary {
    background: %INPUT%; border: 1px solid %LINE%; border-radius: 8px; padding: 10px;
}
QDialog QLabel#hint { color: %DIM%; }
QLabel#settingsDialogTitle { font-size: 18px; font-weight: 700; letter-spacing: -0.2px; }
QPushButton[settingsCategory="true"] {
    background: transparent; color: %DIM%; border: 1px solid transparent; border-radius: 7px;
    padding: 5px 12px; font-weight: 600;
}
QPushButton[settingsCategory="true"]:hover { background: %HOVER%; color: %TEXT%; }
QPushButton[settingsCategory="true"]:pressed { background: %ACCENTSOFT%; color: %TEXT%; }
QPushButton[settingsCategory="true"]:checked {
    background: %ACCENTSOFT%; color: %TEXT%; border-color: %ACCENT%;
}
QPushButton[settingsCategory="true"]:focus { border-color: %ACCENT%; }
QPushButton#settingsSave:pressed, QPushButton#newProjectCreate:pressed {
    background: %ACCENTHOVER%; border-color: %ACCENTHOVER%; color: %ONACCENT%;
}
QFrame[settingsDivider="true"] { background: %LINE%; border: none; }
QScrollArea[settingsPage="true"] { background: transparent; border: none; }
QScrollArea[settingsPage="true"] > QWidget > QWidget { background: transparent; }
QWidget#settingsPageGeneral, QWidget#settingsPageProject, QWidget#settingsPageAppearance {
    background: transparent;
}
QFrame#settingsResetConfirm {
    background: %PANELALT%; border: 1px solid %CHIPBORDER%; border-radius: 8px;
}
QLabel#settingsResetConfirmLabel { color: %TEXT%; font-size: 12px; }
QLabel#settingsNoResults { color: %DIM%; font-size: 13px; }

/* ---- Empty states ---- */
QLabel#libraryEmptyTitle { font-size: 15px; font-weight: 600; color: %TEXT%; }
QPushButton#libraryEmptyImport, QPushButton#effectsEmptyAdd,
QPushButton#transitionsEmptyAdd, QPushButton#queueEmptyRender {
    background: %ACCENTSOFT%; color: %TEXT%; border: 1px solid %ACCENT%;
    font-weight: 600; padding: 5px 14px;
}
QPushButton#libraryEmptyImport:hover, QPushButton#effectsEmptyAdd:hover,
QPushButton#transitionsEmptyAdd:hover, QPushButton#queueEmptyRender:hover {
    background: %ACCENT%; color: %ONACCENT%; border-color: %ACCENT%;
}
QPushButton#libraryEmptyImport:pressed, QPushButton#effectsEmptyAdd:pressed,
QPushButton#transitionsEmptyAdd:pressed, QPushButton#queueEmptyRender:pressed {
    background: %ACCENTHOVER%; color: %ONACCENT%; border-color: %ACCENTHOVER%;
}

/* ---- Launcher ---- */
QWidget#launcherWindow { background: %PANEL%; }
QWidget#launcherHeader { background: %WIN%; border-bottom: 1px solid %LINE%; }
QLabel#launcherTitle { font-size: 24px; font-weight: 700; letter-spacing: -0.4px; color: %TEXT%; }
QLabel#launcherSubtitle { color: %DIM%; font-size: 13px; }
QLabel#launcherSection { color: %DIM%; font-size: 11px; font-weight: 700; letter-spacing: 1px; }
QPushButton[launcherAction="true"] { text-align: left; padding: 10px 12px; font-size: 13px; font-weight: 500; }
QPushButton#launcherNewProject { background: %ACCENT%; color: %ONACCENT%; border: 1px solid %ACCENT%; font-weight: 600; }
QPushButton#launcherNewProject:hover { background: %ACCENTHOVER%; border-color: %ACCENTHOVER%; }
QPushButton[launcherRecentButton="true"] { padding: 5px 8px; font-size: 11px; }
QFrame#launcherRow { background: %CARD%; border: 1px solid %LINE%; border-radius: 8px; }
QFrame#launcherRow:hover { background: %HOVER%; border-color: %ACCENT%; }
QLabel#launcherRowName { font-size: 13px; font-weight: 600; color: %TEXT%; }
QLabel#launcherRowPath { color: %DIM%; font-size: 11px; }
QLabel#launcherBadge { background: %ACCENTSOFT%; color: %TEXT%; border-radius: 4px; padding: 1px 6px; font-size: 10px; font-weight: 600; }
QLabel#launcherBadgeWarn { background: %AMBER%; color: #081018; border-radius: 4px; padding: 1px 6px; font-size: 10px; font-weight: 600; }
QLabel#launcherBadgeMissing { background: %RED%; color: #ffffff; border-radius: 4px; padding: 1px 6px; font-size: 10px; font-weight: 600; }
QLabel#launcherMeta { color: %FAINT%; font-size: 11px; }
QLabel#launcherEmpty { color: %DIM%; font-size: 13px; padding: 24px; }
QLabel#launcherError { background: %RED%; color: #ffffff; border-radius: 6px; padding: 8px 10px; font-weight: 500; }
QLabel#launcherDialogTitle { font-size: 17px; font-weight: 700; letter-spacing: -0.2px; }
QLabel#launcherDialogError { background: %RED%; color: #ffffff; border-radius: 5px; padding: 6px 8px; }
QScrollArea#launcherRecents { background: transparent; border: none; }
QWidget#launcherRecentsHost { background: transparent; }
QCheckBox#launcherSkip { color: %DIM%; }
QPushButton#newProjectCreate, QPushButton#settingsSave { background: %ACCENT%; color: %ONACCENT%; border: 1px solid %ACCENT%; font-weight: 600; }
QPushButton#newProjectCreate:hover, QPushButton#settingsSave:hover { background: %ACCENTHOVER%; border-color: %ACCENTHOVER%; }
)")
        .replace(QStringLiteral("%WIN%"), win)
        .replace(QStringLiteral("%PANELALT%"), alt)
        .replace(QStringLiteral("%PANEL%"), bg)
        .replace(QStringLiteral("%ALT%"), alt)
        .replace(QStringLiteral("%LINE%"), line)
        .replace(QStringLiteral("%TEXT%"), text)
        .replace(QStringLiteral("%DIM%"), dim)
        .replace(QStringLiteral("%FAINT%"), c.textFaint.name())
        .replace(QStringLiteral("%ACCENTSOFT%"), c.accentSoft.name())
        .replace(QStringLiteral("%ACCENTHOVER%"), accentHover)
        .replace(QStringLiteral("%ONACCENT%"), onAccent)
        .replace(QStringLiteral("%ACCENT%"), accent)
        .replace(QStringLiteral("%CHIPBORDER%"), c.chipBorder.name())
        .replace(QStringLiteral("%INPUT%"), input)
        .replace(QStringLiteral("%HOVER%"), hover)
        .replace(QStringLiteral("%CARD%"), card)
        .replace(QStringLiteral("%PILL%"), dark ? QStringLiteral("#4a4a4d") : QStringLiteral("#d5d5da"))
        .replace(QStringLiteral("%PILLHOVER%"), dark ? QStringLiteral("#5c5c61") : QStringLiteral("#c3c3ca"))
        .replace(QStringLiteral("%PILLTEXT%"), dark ? QStringLiteral("#ececef") : QStringLiteral("#25252a"))
        .replace(QStringLiteral("%PILLTEXTHOVER%"), dark ? QStringLiteral("#ffffff") : QStringLiteral("#111114"))
        .replace(QStringLiteral("%VIEWHEADER%"), dark ? QStringLiteral("#373737") : QStringLiteral("#e4e4e8"))
        .replace(QStringLiteral("%MONO%"), Theme::monoFontFamily())
        .replace(QStringLiteral("%RED%"), c.red.name())
        .replace(QStringLiteral("%AMBER%"), c.amber.name());
    if (compact) {
        // Compact density for laptop screens: tighter toolbar, button, list
        // and input padding on top of the comfortable stylesheet above.
        sheet += QStringLiteral(R"(
/* ---- Compact density ---- */
QToolBar { spacing: 0px; }
QToolBar[pill="true"] { padding: 1px 3px; border-radius: 12px; }
QToolBar QToolButton { min-height: 18px; padding: 1px 2px; }
QToolBar#timelineToolbar, QToolBar#timelineToolbarRight { padding: 1px 6px; spacing: 1px; }
QPushButton { padding: 3px 9px; }
QPushButton#toolButton { padding: 2px 6px; }
QPushButton[settingsCategory="true"] { padding: 3px 10px; }
QPushButton[launcherAction="true"] { padding: 7px 10px; }
QPushButton[launcherRecentButton="true"] { padding: 3px 7px; }
QLineEdit, QSpinBox, QDoubleSpinBox, QPlainTextEdit, QComboBox, QKeySequenceEdit { padding: 2px 7px; }
QListWidget::item, QTreeWidget::item, QTableWidget::item { padding: 3px 7px; }
QTabBar::tab { padding: 4px 9px; }
QStatusBar { min-height: 20px; }
QMenu::item { padding: 4px 24px 4px 10px; }
QToolBar#timelineToolbar::separator, QToolBar#timelineToolbarRight::separator { margin: 3px 3px; }
)");
    }
    return sheet;
}

} // namespace

namespace Theme {

bool isDark() {
    return g_dark;
}

const Colors &colors() {
    return g_dark ? kDark : kLight;
}

QColor onAccentColor() {
    return QColor(0xff, 0xff, 0xff);
}

bool resolveDark(const QString &preference) {
    const QString value = preference.trimmed().toLower();
    if (value == QLatin1String("light")) {
        return false;
    }
    if (value == QLatin1String("dark")) {
        return true;
    }
    // "system": follow Windows. Unknown schemes keep the graphite dark default.
    if (const QStyleHints *hints = QGuiApplication::styleHints()) {
        return hints->colorScheme() != Qt::ColorScheme::Light;
    }
    return true;
}

QString storedPreference() {
    return QSettings().value(QStringLiteral("ui/theme"), QStringLiteral("system"))
        .toString().trimmed().toLower();
}

bool compactDensity() {
    return g_compact;
}

int panelMargin() {
    return g_compact ? 5 : 8;
}

double contrastRatio(const QColor &a, const QColor &b) {
    auto luminance = [](const QColor &color) {
        auto linear = [](double channel) {
            return channel <= 0.03928 ? channel / 12.92
                                      : std::pow((channel + 0.055) / 1.055, 2.4);
        };
        return 0.2126 * linear(color.redF()) + 0.7152 * linear(color.greenF())
            + 0.0722 * linear(color.blueF());
    };
    const double la = luminance(a);
    const double lb = luminance(b);
    return (std::max(la, lb) + 0.05) / (std::min(la, lb) + 0.05);
}

QString uiFontFamily() {
    static const QString family = [] {
        loadAppleFonts();
        // SF Pro Text is Apple's optical size for interface text; SF Pro
        // Display covers the larger labels and is the face commonly present
        // outside macOS. Either keeps the same family attributes and weights.
        return firstInstalledFamily(
            {
                QStringLiteral("SF Pro Text"),
                QStringLiteral("SF Pro Display"),
                QStringLiteral("SF Pro"),
                QStringLiteral("SF UI Text"),
                QStringLiteral("SF UI Display"),
            },
            QStringLiteral("Segoe UI"));
    }();
    return family;
}

QString monoFontFamily() {
    static const QString family = [] {
        loadAppleFonts();
        return firstInstalledFamily(
            {
                QStringLiteral("SF Mono"),
                QStringLiteral("SF Mono Text"),
                QStringLiteral("Cascadia Mono"),
                QStringLiteral("Consolas"),
            },
            QStringLiteral("monospace"));
    }();
    return family;
}

void apply(QApplication &app, bool dark, bool compact) {
    g_dark = dark;
    g_compact = compact;
    const Colors &c = colors();
    if (QStyle *fusion = QStyleFactory::create(QStringLiteral("Fusion"))) {
        app.setStyle(fusion);
    }

    QPalette palette;
    palette.setColor(QPalette::Window, c.windowBg);
    palette.setColor(QPalette::WindowText, c.text);
    palette.setColor(QPalette::Base, c.inputBg);
    palette.setColor(QPalette::AlternateBase, c.panelAlt);
    palette.setColor(QPalette::Text, c.text);
    palette.setColor(QPalette::Button, c.cardBg);
    palette.setColor(QPalette::ButtonText, c.text);
    palette.setColor(QPalette::Highlight, c.accent);
    palette.setColor(QPalette::HighlightedText, Theme::onAccentColor());
    palette.setColor(QPalette::ToolTipBase, c.panelAlt);
    palette.setColor(QPalette::ToolTipText, c.text);
    palette.setColor(QPalette::PlaceholderText, c.textFaint);
    palette.setColor(QPalette::Mid, c.line);
    palette.setColor(QPalette::Dark, c.chipBorder);
    palette.setColor(QPalette::Disabled, QPalette::Text, c.textFaint);
    palette.setColor(QPalette::Disabled, QPalette::ButtonText, c.textFaint);
    app.setPalette(palette);

    QFont font(uiFontFamily());
    font.setPixelSize(13);
    app.setFont(font);

    app.setStyleSheet(buildStyleSheet(c, dark, compact));
}

void applyPreference(QApplication &app, const QString &preference, bool compact) {
    apply(app, resolveDark(preference), compact);
}

void applyStored(QApplication &app) {
    const QSettings settings;
    const QString preference = settings.value(QStringLiteral("ui/theme"), QStringLiteral("system"))
                                   .toString().trimmed().toLower();
    const bool compact = settings.value(QStringLiteral("ui/density"), QStringLiteral("comfortable"))
                             .toString().trimmed().toLower() == QLatin1String("compact");
    applyPreference(app, preference, compact);
}

} // namespace Theme
