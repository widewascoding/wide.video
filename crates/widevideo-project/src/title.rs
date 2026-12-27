//! Native title (`kdenlivetitle`) XML: generate the embedded `xmldata` of a
//! title producer from the typed model and read it back on import.
//!
//! The representation was chosen from the installed Kdenlive/MLT toolchain:
//! a `kdenlivetitle` producer with an empty `resource` and the title document
//! in the `xmldata` property renders identically to a file-backed title and is
//! self-contained in the project file.

use widevideo_core::{Title, DEFAULT_TITLE_COLOR, DEFAULT_TITLE_FONT_SIZE};

/// Font family used for generated titles. DejaVu Sans ships with the
/// Kdenlive/MLT runtime and rendered the prototype title correctly.
pub const TITLE_FONT_FAMILY: &str = "DejaVu Sans";

/// Convert `#rrggbb` to Kdenlive's `r,g,b,a` attribute form.
pub fn title_color_to_rgba(color: &str) -> Option<String> {
    let canonical = widevideo_core::normalize_hex_color(color)?;
    let hex = &canonical[1..];
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(format!("{r},{g},{b},255"))
}

/// Convert Kdenlive's `r,g,b[,a]` attribute form to `#rrggbb`.
pub fn rgba_to_title_color(rgba: &str) -> Option<String> {
    let parts: Vec<&str> = rgba.split(',').map(str::trim).collect();
    if parts.len() < 3 {
        return None;
    }
    let r: u8 = parts[0].parse().ok()?;
    let g: u8 = parts[1].parse().ok()?;
    let b: u8 = parts[2].parse().ok()?;
    Some(format!("#{r:02x}{g:02x}{b:02x}"))
}

fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Build the `<kdenlivetitle>` document stored in a producer's `xmldata`.
/// The text is centred approximately from its character count and font size;
/// the background is fully transparent and the text has no outline.
pub fn title_xmldata(title: &Title, width: u32, height: u32, duration_in_frames: i64) -> String {
    let width = width.max(1);
    let height = height.max(1);
    let out = (duration_in_frames - 1).max(0);
    let font_size = title.font_size.max(1);
    let color = title_color_to_rgba(&title.color).unwrap_or_else(|| "255,255,255,255".into());
    let lines: Vec<&str> = title.text.split('\n').collect();
    let max_chars = lines
        .iter()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0) as f64;
    let est_width = max_chars * f64::from(font_size) * 0.58;
    let est_height = lines.len() as f64 * f64::from(font_size) * 1.25;
    let x = ((f64::from(width) - est_width) / 2.0).max(0.0).round() as i64;
    let y = ((f64::from(height) - est_height) / 2.0).max(0.0).round() as i64;
    format!(
        "<kdenlivetitle width=\"{width}\" height=\"{height}\" out=\"{out}\" LC_NUMERIC=\"C\">\n \
<item z-index=\"0\" type=\"QGraphicsTextItem\">\n  \
<position x=\"{x}\" y=\"{y}\">\n   \
<transform>1,0,0,0,1,0,0,0,1</transform>\n  \
</position>\n  \
<content font-color=\"{color}\" font-outline-color=\"0,0,0,255\" font-pixel-size=\"{font_size}\" font-italic=\"0\" font-underline=\"0\" font-weight=\"50\" font=\"{font}\" font-outline=\"0\">{text}</content>\n \
</item>\n \
<startviewport rect=\"0,0,{width},{height}\"/>\n \
<endviewport rect=\"0,0,{width},{height}\"/>\n \
<background color=\"0,0,0,0\"/>\n\
</kdenlivetitle>",
        color = color,
        font = escape_attr(TITLE_FONT_FAMILY),
        text = escape_text(&title.text),
    )
}

/// Parse an embedded title document that the editable [`Title`] model can
/// reproduce exactly.
///
/// Only a plain single-text-item document qualifies: exactly one
/// `QGraphicsTextItem`, normal styling (`DejaVu Sans`, normal weight, no
/// italic/underline/outline), an identity transform, a transparent background,
/// full-frame viewports, no other items or nested elements and no unknown
/// attributes. Anything richer - multi-item titles, shapes, images, custom
/// fonts, outlines, coloured backgrounds, transforms - is rejected with a
/// reason so the bridge can keep it opaque instead of silently flattening it
/// when the title is edited.
pub fn parse_editable_title(xmldata: &str) -> Result<Title, String> {
    let doc = roxmltree::Document::parse(xmldata)
        .map_err(|err| format!("malformed title document: {err}"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "kdenlivetitle" {
        return Err(format!(
            "unexpected root element <{}>",
            root.tag_name().name()
        ));
    }
    let width = root
        .attribute("width")
        .and_then(|value| value.trim().parse::<u32>().ok());
    let height = root
        .attribute("height")
        .and_then(|value| value.trim().parse::<u32>().ok());
    let mut items = Vec::new();
    for child in root.children().filter(|node| node.is_element()) {
        match child.tag_name().name() {
            "item" => items.push(child),
            "startviewport" | "endviewport" => {
                if let (Some(w), Some(h)) = (width, height) {
                    let wanted = format!("0,0,{w},{h}");
                    let rect = child.attribute("rect").map(|r| r.trim().to_string());
                    if rect.as_deref() != Some(wanted.as_str()) {
                        return Err(format!(
                            "viewport rect '{}' differs from the full frame {w}x{h}",
                            rect.unwrap_or_default()
                        ));
                    }
                }
            }
            "background" => {
                let color = child.attribute("color").unwrap_or("");
                let parts: Vec<&str> = color.split(',').map(str::trim).collect();
                let alpha = parts.get(3).and_then(|a| a.parse::<u16>().ok());
                if parts.len() < 3 || alpha != Some(0) {
                    return Err(format!("title has a non-transparent background '{color}'"));
                }
            }
            other => {
                return Err(format!(
                    "unsupported element <{other}> in the title document"
                ))
            }
        }
    }
    if items.is_empty() {
        return Err("title contains no text item".into());
    }
    if items.len() > 1 {
        return Err(format!(
            "title contains {} items (multi-item titles are not editable as plain text)",
            items.len()
        ));
    }
    let item = items[0];
    if item.attribute("type") != Some("QGraphicsTextItem") {
        return Err(format!(
            "title item type '{}' is not an editable text item",
            item.attribute("type").unwrap_or("")
        ));
    }
    let mut content_node = None;
    let mut position_node = None;
    for child in item.children().filter(|node| node.is_element()) {
        match child.tag_name().name() {
            "content" if content_node.is_none() => content_node = Some(child),
            "position" if position_node.is_none() => position_node = Some(child),
            "content" | "position" => {
                return Err("title item has duplicate position/content elements".into())
            }
            other => {
                return Err(format!(
                    "unsupported element <{other}> on the title item"
                ))
            }
        }
    }
    if let Some(position) = position_node {
        for child in position.children().filter(|node| node.is_element()) {
            if child.tag_name().name() != "transform" {
                return Err(format!(
                    "unsupported element <{}> in the title position",
                    child.tag_name().name()
                ));
            }
            let transform = child.text().unwrap_or("").trim();
            if transform != "1,0,0,0,1,0,0,0,1" {
                return Err("title text is rotated, scaled or skewed".into());
            }
        }
    }
    let content = content_node.ok_or_else(|| "title item has no content".to_string())?;
    if content.children().any(|node| node.is_element()) {
        return Err("title text contains nested formatting elements".into());
    }
    for attr in content.attributes() {
        match attr.name() {
            "font" => {
                if attr.value() != TITLE_FONT_FAMILY {
                    return Err(format!(
                        "title uses font '{}' (only '{TITLE_FONT_FAMILY}' is editable)",
                        attr.value()
                    ));
                }
            }
            "font-weight" => {
                if attr.value().trim() != "50" {
                    return Err(format!("title uses font-weight '{}'", attr.value()));
                }
            }
            "font-italic" | "font-underline" | "font-outline" => {
                if attr.value().trim() != "0" {
                    return Err(format!(
                        "title uses non-default {}='{}'",
                        attr.name(),
                        attr.value()
                    ));
                }
            }
            "font-outline-color" | "font-pixel-size" | "font-color" => {}
            other => return Err(format!("unsupported text attribute '{other}'")),
        }
    }
    let text: String = content
        .children()
        .filter_map(|child| if child.is_text() { child.text() } else { None })
        .collect();
    let font_size = content
        .attribute("font-pixel-size")
        .and_then(|value| value.trim().parse::<f64>().ok())
        .map(|value| value.round().clamp(1.0, f64::from(u32::MAX)) as u32)
        .unwrap_or(DEFAULT_TITLE_FONT_SIZE);
    let color = match content.attribute("font-color") {
        Some(raw) => {
            let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
            let alpha = parts.get(3).and_then(|a| a.parse::<u16>().ok());
            if parts.len() >= 4 && alpha != Some(255) {
                return Err(format!("title text colour '{raw}' is not opaque"));
            }
            rgba_to_title_color(raw)
                .ok_or_else(|| format!("title text colour '{raw}' is not a colour"))?
        }
        None => DEFAULT_TITLE_COLOR.to_string(),
    };
    let title = Title {
        text,
        font_size,
        color,
    };
    title.normalized()
}

/// Extract the editable title fields from a producer's `xmldata`. Returns
/// `None` when the document is malformed, not a plain single-text-item title
/// (see [`parse_editable_title`]) or does not satisfy the title model
/// constraints (e.g. empty text). Such titles must be treated as opaque.
pub fn parse_title_xmldata(xmldata: &str) -> Option<Title> {
    parse_editable_title(xmldata).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use widevideo_core::Frame;

    #[test]
    fn generated_xmldata_round_trips_through_the_parser() {
        let title = Title {
            text: "Héllo Ω — 世界 & <friends>".into(),
            font_size: 64,
            color: "#ffcc00".into(),
        };
        let xml = title_xmldata(&title, 1280, 720, Frame(125).get());
        assert!(xml.starts_with("<kdenlivetitle width=\"1280\" height=\"720\" out=\"124\""));
        assert!(xml.contains("font-color=\"255,204,0,255\""));
        assert!(xml.contains("font-pixel-size=\"64\""));
        assert!(xml.contains("Héllo Ω — 世界 &amp; &lt;friends&gt;"));
        assert!(xml.contains("<background color=\"0,0,0,0\"/>"));
        let parsed = parse_title_xmldata(&xml).expect("parses back");
        assert_eq!(parsed, title);
        // Parsing the raw text also works (as stored inside a property value).
        assert_eq!(parse_title_xmldata(&xml), Some(title));
    }

    #[test]
    fn parser_rejects_malformed_or_non_text_documents() {
        assert!(parse_title_xmldata("").is_none());
        assert!(parse_title_xmldata("<other/>").is_none());
        assert!(parse_title_xmldata(
            "<kdenlivetitle width=\"100\" height=\"100\"><item type=\"QGraphicsRectItem\"/></kdenlivetitle>"
        )
        .is_none());
        // Empty text is not a valid editable title.
        assert!(parse_title_xmldata(
            "<kdenlivetitle width=\"100\" height=\"100\"><item type=\"QGraphicsTextItem\"><content font-pixel-size=\"20\" font-color=\"255,0,0,255\"></content></item></kdenlivetitle>"
        )
        .is_none());
    }

    fn plain_item(font_attr: &str, item_extra: &str) -> String {
        format!(
            "<kdenlivetitle width=\"100\" height=\"100\" out=\"9\"><item z-index=\"0\" type=\"QGraphicsTextItem\">{item_extra}<position x=\"5\" y=\"5\"><transform>1,0,0,0,1,0,0,0,1</transform></position><content font-color=\"255,255,255,255\" font-pixel-size=\"20\" font=\"DejaVu Sans\" font-weight=\"50\" font-italic=\"0\" font-underline=\"0\" font-outline=\"0\"{font_attr}>Plain</content></item><startviewport rect=\"0,0,100,100\"/><endviewport rect=\"0,0,100,100\"/><background color=\"0,0,0,0\"/></kdenlivetitle>"
        )
    }

    #[test]
    fn plain_single_item_title_is_editable_but_richer_titles_are_rejected_with_a_reason() {
        // A plain single text item in the generated style is editable.
        assert_eq!(
            parse_editable_title(&plain_item("", "")).unwrap(),
            Title {
                text: "Plain".into(),
                font_size: 20,
                color: "#ffffff".into(),
            }
        );

        // Multi-item titles (for example a text item plus a rectangle or a
        // second text item) must never be reduced to their first text item.
        let two_text_items = plain_item("", "").replace(
            "</kdenlivetitle>",
            "<item z-index=\"1\" type=\"QGraphicsTextItem\"><content font=\"DejaVu Sans\" font-pixel-size=\"20\">Second</content></item></kdenlivetitle>",
        );
        let reason = parse_editable_title(&two_text_items).unwrap_err();
        assert!(reason.contains("2 items"), "{reason}");
        assert!(parse_title_xmldata(&two_text_items).is_none());
        let with_shape = plain_item(
            "",
            "",
        )
        .replace(
            "</item>",
            "</item><item z-index=\"1\" type=\"QGraphicsRectItem\"><position x=\"0\" y=\"0\"/></item>",
        );
        assert!(parse_editable_title(&with_shape).unwrap_err().contains("items"));

        // Styled titles the three-field model cannot reproduce are rejected.
        let base = plain_item("", "");
        let styled_cases = [
            (r#"font-weight="50""#, r#"font-weight="75""#, "font-weight"),
            (r#"font-italic="0""#, r#"font-italic="1""#, "font-italic"),
            (r#"font-underline="0""#, r#"font-underline="1""#, "font-underline"),
            (r#"font-outline="0""#, r#"font-outline="2""#, "font-outline"),
            (r#"font="DejaVu Sans""#, r#"font="Arial""#, "font 'Arial'"),
            (
                r#"font-outline="0""#,
                r#"font-outline="0" shadow="1""#,
                "unsupported text attribute",
            ),
        ];
        for (from, to, needle) in styled_cases {
            assert!(base.contains(from), "{from}");
            let xml = base.replacen(from, to, 1);
            let reason = parse_editable_title(&xml).unwrap_err();
            assert!(reason.contains(needle), "{needle}: {reason}");
        }
        let non_transparent = plain_item("", "").replace(
            r#"<background color="0,0,0,0"/>"#,
            r#"<background color="0,40,120,255"/>"#,
        );
        assert!(parse_editable_title(&non_transparent)
            .unwrap_err()
            .contains("non-transparent background"));
        let rotated = plain_item("", "").replace(
            "<transform>1,0,0,0,1,0,0,0,1</transform>",
            "<transform>0,1,0,-1,0,0,0,0,1</transform>",
        );
        assert!(parse_editable_title(&rotated)
            .unwrap_err()
            .contains("rotated"));
        let rich_text = plain_item("", "").replace(">Plain</content>", "><b>Plain</b></content>");
        assert!(parse_editable_title(&rich_text)
            .unwrap_err()
            .contains("nested formatting"));
        let bad_viewport = plain_item("", "").replace(
            r#"<startviewport rect="0,0,100,100"/>"#,
            r#"<startviewport rect="0,0,50,100"/>"#,
        );
        assert!(parse_editable_title(&bad_viewport)
            .unwrap_err()
            .contains("viewport"));
        // Text with non-opaque alpha would lose its transparency on edit.
        let translucent = plain_item("", "").replace(
            r#"font-color="255,255,255,255""#,
            r#"font-color="255,255,255,128""#,
        );
        assert!(parse_editable_title(&translucent).is_err());
    }

    #[test]
    fn colour_helpers_convert_between_hex_and_kdenlive_rgba() {
        assert_eq!(title_color_to_rgba("#0a1B2c").as_deref(), Some("10,27,44,255"));
        assert_eq!(rgba_to_title_color("255,220,40,255").as_deref(), Some("#ffdc28"));
        assert_eq!(rgba_to_title_color("1,2"), None);
        assert_eq!(title_color_to_rgba("nope"), None);
    }
}
