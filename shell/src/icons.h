#pragma once

#include <QColor>
#include <QIcon>
#include <QString>
#include <QStringList>

class QAbstractButton;
class QAction;

/// Theme-aware SVG icon registry for the desktop shell.
///
/// Every icon is a Lucide outline (or a local custom SVG) stored under
/// `shell/assets/icons/` and compiled through `shell/resources.qrc` at the
/// `/icons` prefix. The bundled source uses `currentColor` for its stroke;
/// the icon engine swaps that colour for the active Theme palette when it
/// paints, so dark and light themes (and disabled/checked states) work without
/// shipping duplicate assets or an icon font.
namespace Icons {

/// Theme-aware icon: normal uses textDim, active uses text, checked/selected
/// uses accent and disabled uses textFaint.
QIcon icon(const QString &name);

/// Icon painted in a fixed colour (normal/active/selected states). Useful on
/// accent-filled primary buttons, where the normal palette colour would have
/// too little contrast. Disabled still falls back to textFaint.
QIcon icon(const QString &name, const QColor &fixedColor);

/// Checked-state icon for toggles drawn on a filled accent surface (pill
/// toolbars): the On state uses the on-accent colour instead of the accent.
QIcon toggleIcon(const QString &name);

bool has(const QString &name);
QStringList names();
int count();

/// Resource path for an icon name, e.g. `:/icons/play.svg`.
QString resourcePath(const QString &name);

/// Convenience helpers for standard widgets.
void setButtonIcon(QAbstractButton *button, const QString &name, int size = 16,
                   bool textBeside = true, const QColor &fixedColor = QColor());
void setActionIcon(QAction *action, const QString &name);
void setActionIcon(QAction *action, const QString &name, bool onAccentWhenChecked);

} // namespace Icons
