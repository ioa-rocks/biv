//! The projection and thumbnail format belong to BIV, not the index library.
use exif::{Exif, In, Tag, Value};
use libvips::ops;
use std::io::Cursor;

pub const FORMAT: &str = "biv.jpeg-320.v1";

pub fn supported(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "avif"
            | "bmp"
            | "gif"
            | "heic"
            | "heif"
            | "jpeg"
            | "jpg"
            | "jxl"
            | "png"
            | "tif"
            | "tiff"
            | "webp"
            | "nef"
            | "nrw"
    )
}

pub fn thumbnail(bytes: &[u8]) -> Option<Vec<u8>> {
    let thumb = ops::thumbnail_buffer_with_opts(
        bytes,
        320,
        &ops::ThumbnailBufferOptions {
            height: 320,
            size: ops::Size::Down,
            ..Default::default()
        },
    )
    .ok()?;
    ops::jpegsave_buffer_with_opts(
        &thumb,
        &ops::JpegsaveBufferOptions {
            keep: ops::ForeignKeep::None,
            q: 80,
            ..Default::default()
        },
    )
    .ok()
}

fn ascii(data: &Exif, tag: Tag) -> Option<String> {
    let Value::Ascii(values) = &data.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    Some(
        String::from_utf8_lossy(values.first()?)
            .trim()
            .replace(char::is_control, " "),
    )
}

fn date(text: &str) -> Option<String> {
    let mut parts = text.get(..10)?.split(':');
    let year = parts.next()?.parse::<i32>().ok()?;
    let month = parts.next()?.parse::<u8>().ok()?.try_into().ok()?;
    let day = parts.next()?.parse().ok()?;
    Some(
        time::Date::from_calendar_date(year, month, day)
            .ok()?
            .to_string(),
    )
}

fn coordinates(data: &Exif) -> Option<String> {
    let lat = degrees(data, Tag::GPSLatitude, Tag::GPSLatitudeRef, b'N', b'S', 90.)?;
    let lon = degrees(
        data,
        Tag::GPSLongitude,
        Tag::GPSLongitudeRef,
        b'E',
        b'W',
        180.,
    )?;
    Some(format!("{lat:.6}, {lon:.6}"))
}

pub fn fields(bytes: Option<&[u8]>, mtime: Option<i64>) -> String {
    let exif = bytes.and_then(|b| {
        exif::Reader::new()
            .read_from_container(&mut Cursor::new(b))
            .ok()
    });
    let tag = |t| exif.as_ref().and_then(|data| ascii(data, t));
    let date = [Tag::DateTimeOriginal, Tag::DateTimeDigitized, Tag::DateTime]
        .into_iter()
        .find_map(|t| date(&tag(t)?))
        .or_else(|| {
            Some(
                time::OffsetDateTime::from_unix_timestamp(mtime?)
                    .ok()?
                    .date()
                    .to_string(),
            )
        })
        .unwrap_or_default();
    let camera = format!(
        "{} {}",
        tag(Tag::Make).unwrap_or_default(),
        tag(Tag::Model).unwrap_or_default()
    );
    let gps = exif.as_ref().and_then(coordinates).unwrap_or_default();
    format!("{date}\t{}\t{gps}", camera.trim())
}
fn degrees(
    data: &Exif,
    coord: Tag,
    reference: Tag,
    positive: u8,
    negative: u8,
    max: f64,
) -> Option<f64> {
    let Value::Rational(v) = &data.get_field(coord, In::PRIMARY)?.value else {
        return None;
    };
    let Value::Ascii(refs) = &data.get_field(reference, In::PRIMARY)?.value else {
        return None;
    };
    let [d, m, s] = v.as_slice() else { return None };
    let (d, m, s) = (d.to_f64(), m.to_f64(), s.to_f64());
    let value = d + m / 60. + s / 3600.;
    if !(0.0..=max).contains(&value) || m >= 60. || s >= 60. {
        return None;
    }
    match refs.first()?.as_slice() {
        [a] if *a == positive => Some(value),
        [a] if *a == negative => Some(-value),
        _ => None,
    }
}
