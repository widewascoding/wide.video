#pragma once

#include <QColor>
#include <QDateTime>
#include <QImage>
#include <QJsonObject>
#include <QStyledItemDelegate>

/// Library (media bin) presentation helpers: kind classification and the
/// custom-painted thumbnail tile used by the FCP-style media library grid.
namespace Library {

/// Item data roles shared between the window and the delegate.
enum Role {
    RoleSourceId = Qt::UserRole + 4,
    RoleKind = Qt::UserRole + 10,
    RoleThumbnail = Qt::UserRole + 11,
    RoleLength = Qt::UserRole + 12,
    RoleService = Qt::UserRole + 13,
    RoleDurationText = Qt::UserRole + 14,
    /// "proxied" (a fresh editing proxy exists), "stale" (a proxy exists but
    /// the source changed since it was generated), "candidate" (real media
    /// file with no proxy yet) or empty (not proxy-able, e.g. generators,
    /// audio-only).
    RoleProxy = Qt::UserRole + 15,
    /// True when the source is marked as a favorite.
    RoleFavorite = Qt::UserRole + 16,
    /// Comma-separated keywords shown under the source card (canonical order).
    RoleKeywords = Qt::UserRole + 17,
    /// Lower-case search haystack: title, id, service and keywords.
    RoleSearchText = Qt::UserRole + 18,
    /// True when a real video file is on disk and its thumbnail still has to
    /// be fetched in the background (visible rows are queued lazily).
    RoleNeedsThumbnail = Qt::UserRole + 19,
    /// Number of timeline clips that reference the source (0 when unused).
    RoleUsageCount = Qt::UserRole + 20,
    /// When the source was added to the library (invalid when unknown).
    RoleAdded = Qt::UserRole + 21,
    /// Codec, resolution, frame rate, audio and path shown in the details strip.
    RoleDetails = Qt::UserRole + 22,
};

/// The date/time a source was added to the library. New imports store
/// `widevideo:added` in `Source.extra`; older sources return an invalid value.
QDateTime addedFromExtra(const QJsonObject &extra);

/// One-line media details for the details strip: codec, resolution, frame
/// rate, duration, audio channels and full path. `probe` is the `media.probe`
/// result (empty when unavailable) and `length` the source length in frames.
QString detailsText(const QJsonObject &source, const QJsonObject &probe, int length, double fps);

enum Kind { Video = 0, Audio = 1, Other = 2, Title = 3 };

Kind kindFor(const QJsonObject &source);
/// "Video" / "Audio" / "Generator" / "Title" filter bucket name for a source.
QString kindName(Kind kind);
/// `mm:ss` (or `m:ss:ff`) duration badge for a source with a known length.
QString durationLabel(int frames, double fps);

/// Library metadata mirrors `widevideo_core::library`: favorite flags and
/// keyword lists live in `Source.extra` under `widevideo:favorite` and
/// `widevideo:keywords`. These helpers parse/serialize the same canonical form
/// as the Rust core so the shell and bridge never disagree.
bool favoriteFromExtra(const QJsonObject &extra);
/// Lenient comma-separated parse: trim, drop empties and case-insensitive
/// duplicates while keeping the first spelling and order.
QStringList parseKeywords(const QString &raw);
/// Validate and normalize a list for `set_source_metadata`.
QString normalizeKeywords(const QStringList &raw, QStringList *out = nullptr);
QString encodeKeywords(const QStringList &keywords);

/// Tile delegate: rounded card, thumbnail (or a tinted placeholder glyph with
/// the kind icon), caption, codec chip and duration badge.
class LibraryDelegate : public QStyledItemDelegate {
    Q_OBJECT
public:
    explicit LibraryDelegate(QObject *parent = nullptr);

    void paint(QPainter *painter, const QStyleOptionViewItem &option,
               const QModelIndex &index) const override;
    QSize sizeHint(const QStyleOptionViewItem &option, const QModelIndex &index) const override;
};

} // namespace Library
