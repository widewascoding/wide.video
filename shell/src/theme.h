#pragma once

#include <QColor>
#include <QString>

class QApplication;

/// Shell 2.0 visual system: one palette for custom-painted widgets and one
/// application stylesheet for standard controls, in a dark and a light
/// variant. The default is the neutral graphite dark theme.
namespace Theme {

struct Colors {
    QColor windowBg;
    QColor panelBg;
    QColor panelAlt;
    QColor rowEven;
    QColor rowOdd;
    QColor headerBg;
    QColor headerActive;
    QColor line;
    QColor text;
    QColor textDim;
    QColor textFaint;
    QColor accent;
    QColor accentSoft;
    QColor video;
    QColor audio;
    QColor amber;
    QColor red;
    QColor green;
    QColor purple;
    QColor rulerBg;
    QColor trackBg;
    QColor chipBg;
    QColor chipBorder;
    QColor inputBg;
    QColor hoverBg;
    QColor viewerBg;
    QColor cardBg;
};

bool isDark();
const Colors &colors();
/// Text and icon colour used on top of the accent fill in both themes.
QColor onAccentColor();

/// Resolve a stored ui/theme preference. "dark" and "light" are manual
/// overrides; anything else ("system") follows the Windows color scheme.
bool resolveDark(const QString &preference);
/// Stored ui/theme preference, defaulting to "system".
QString storedPreference();
/// True when the Compact density preference is active.
bool compactDensity();
/// Inner padding for inspector and panel layouts: 8 px comfortable, 5 px compact.
int panelMargin();

/// Smallest text size in pixels used anywhere in the shell (HIG asks for 10 pt
/// minimum at default size). Custom-painted labels and the stylesheet stay at
/// or above this floor.
constexpr int kMinTextPx = 10;

/// WCAG relative-luminance contrast ratio between two opaque colours, from 1
/// (identical) to 21 (black on white). Used by the smoke test to keep the
/// palette above 4.5:1 for body-sized text.
double contrastRatio(const QColor &a, const QColor &b);

/// Apple system faces when they are available on this machine (SF Pro for the
/// interface, SF Mono for timecode), otherwise the closest Windows fallback.
/// Resolved once, after QApplication exists.
QString uiFontFamily();
QString monoFontFamily();

/// Apply the palette + stylesheet to the application (Fusion style, custom
/// typography and compact control chrome). Safe to call again to switch theme.
void apply(QApplication &app, bool dark, bool compact = false);
/// Apply a stored preference ("system", "dark" or "light") plus density.
void applyPreference(QApplication &app, const QString &preference, bool compact);
/// Apply the ui/theme and ui/density settings currently stored in QSettings.
void applyStored(QApplication &app);

} // namespace Theme
