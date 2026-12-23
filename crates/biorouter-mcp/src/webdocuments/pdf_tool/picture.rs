//! One image of a PDF as a picture file that opens.
//!
//! A PDF keeps an image as bytes packed by zero or more filters. A JPEG or JPEG 2000 is a whole
//! file inside, and is saved as it is. Anything else is bare pixels, which mean nothing without the
//! size and colours the PDF states beside them, so they are written as a PNG. An image that cannot
//! be written as a real picture is an error that says why, never a file that does not open.

use lopdf::{Dictionary, Document, Object, Stream};
use std::io::Cursor;

use super::entry;

/// Larger than any scan, and small enough to hold in memory: 20,000 by 10,000 pixels.
const MAX_PIXELS: usize = 200_000_000;

pub(super) struct Picture {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
    pub width: usize,
    pub height: usize,
    pub bits: usize,
}

pub(super) fn read(doc: &Document, stream: &Stream) -> Result<Picture, String> {
    let dict = &stream.dict;
    let size = |key: &[u8]| {
        entry(doc, dict, key)
            .and_then(|value| value.as_i64().ok())
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0)
    };
    let (width, height) = (size(b"Width"), size(b"Height"));
    let mask = matches!(entry(doc, dict, b"ImageMask"), Some(Object::Boolean(true)));
    let bits = if mask { 1 } else { size(b"BitsPerComponent") };
    let filters = filters(doc, dict);
    let whole = |extension, bits| {
        Ok(Picture {
            bytes: unpack(doc, stream, &filters[..filters.len() - 1])?,
            extension,
            width,
            height,
            bits,
        })
    };
    match filters.last().map(Vec::as_slice) {
        Some(b"DCTDecode" | b"DCT") => return whole(".jpg", 8),
        Some(b"JPXDecode") => return whole(".jp2", bits.max(8)),
        Some(b"CCITTFaxDecode" | b"CCF") => {
            return Err("a fax encoded scan (CCITT), which this tool cannot save".into())
        }
        Some(b"JBIG2Decode") => {
            return Err("a JBIG2 encoded scan, which this tool cannot save".into())
        }
        _ => {}
    }

    let pixels = width
        .checked_mul(height)
        .filter(|&pixels| pixels > 0 && pixels <= MAX_PIXELS)
        .ok_or_else(|| format!("an image of {width}x{height} pixels, which cannot be saved"))?;
    if !matches!(bits, 1 | 2 | 4 | 8 | 16) {
        return Err(format!("an image with {bits} bits per component"));
    }
    let colors = if mask {
        Colors::Gray
    } else {
        entry(doc, dict, b"ColorSpace")
            .and_then(|space| Colors::read(doc, space, 0))
            .ok_or("an image in a colour space this tool cannot save")?
    };
    let samples = samples(
        &unpack(doc, stream, &filters)?,
        width * colors.components(),
        height,
        bits,
    )?;
    let turned = entry(doc, dict, b"Decode")
        .and_then(|decode| decode.as_array().ok())
        .and_then(|decode| {
            Some((
                decode.first()?.as_float().ok()?,
                decode.get(1)?.as_float().ok()?,
            ))
        })
        .is_some_and(|(first, last)| first > last);
    let (data, kind) = colors.paint(samples, bits, turned, pixels);
    let mut bytes = Cursor::new(Vec::new());
    image::write_buffer_with_format(
        &mut bytes,
        &data,
        width as u32,
        height as u32,
        kind,
        image::ImageOutputFormat::Png,
    )
    .map_err(|error| format!("an image that could not be written as a PNG ({error})"))?;
    Ok(Picture {
        bytes: bytes.into_inner(),
        extension: ".png",
        width,
        height,
        bits,
    })
}

fn filters(doc: &Document, dict: &Dictionary) -> Vec<Vec<u8>> {
    match entry(doc, dict, b"Filter") {
        Some(Object::Name(name)) => vec![name.clone()],
        Some(Object::Array(names)) => names
            .iter()
            .filter_map(|name| doc.dereference(name).ok()?.1.as_name().ok())
            .map(<[u8]>::to_vec)
            .collect(),
        _ => Vec::new(),
    }
}

/// The stream's bytes with `filters`, the first ones it was packed with, undone.
fn unpack(doc: &Document, stream: &Stream, filters: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let mut bytes = stream.content.clone();
    for (at, filter) in filters.iter().enumerate() {
        let mut dict = Dictionary::new();
        dict.set("Filter", Object::Name(filter.clone()));
        if let Some(settings) = settings(doc, &stream.dict, at)? {
            dict.set("DecodeParms", settings);
        }
        bytes = Stream::new(dict, bytes).get_plain_content().map_err(|_| {
            format!(
                "an image packed with {}, which this tool cannot undo",
                String::from_utf8_lossy(filter)
            )
        })?;
    }
    Ok(bytes)
}

/// The settings of the filter at `at`: one dictionary, or one per filter.
fn settings(doc: &Document, dict: &Dictionary, at: usize) -> Result<Option<Dictionary>, String> {
    let settings = match entry(doc, dict, b"DecodeParms") {
        Some(Object::Dictionary(settings)) if at == 0 => settings,
        Some(Object::Array(all)) => {
            match all
                .get(at)
                .and_then(|one| doc.dereference(one).ok()?.1.as_dict().ok())
            {
                Some(settings) => settings,
                None => return Ok(None),
            }
        }
        _ => return Ok(None),
    };
    let number = |key: &[u8], otherwise: i64| {
        entry(doc, settings, key)
            .and_then(|value| value.as_i64().ok())
            .unwrap_or(otherwise)
    };
    let mut plain = Dictionary::new();
    for key in [
        "Predictor",
        "Colors",
        "BitsPerComponent",
        "Columns",
        "EarlyChange",
    ] {
        if entry(doc, settings, key.as_bytes()).is_some() {
            plain.set(key, number(key.as_bytes(), 1));
        }
    }
    let bits = number(b"BitsPerComponent", 8);
    if number(b"Predictor", 1) == 2 {
        return Err("an image packed with a TIFF predictor, which this tool cannot undo".into());
    }
    // The library counts a row in whole bytes, so a row of smaller samples is given to it as bytes.
    if number(b"Predictor", 1) >= 10 && (1..8).contains(&bits) {
        let row = number(b"Columns", 1)
            .saturating_mul(number(b"Colors", 1))
            .saturating_mul(bits);
        plain.set("Columns", row.saturating_add(7) / 8);
        plain.set("Colors", 1);
        plain.set("BitsPerComponent", 8);
    }
    Ok(Some(plain))
}

/// One sample per byte, as the image stores them. A row starts on a whole byte.
fn samples(data: &[u8], per_row: usize, rows: usize, bits: usize) -> Result<Vec<u8>, String> {
    let row_bytes = (per_row * bits).div_ceil(8);
    if data.len() < row_bytes * rows {
        return Err("an image whose data is cut short".into());
    }
    let mut out = Vec::with_capacity(per_row * rows);
    for row in data.chunks_exact(row_bytes).take(rows) {
        match bits {
            8 => out.extend_from_slice(row),
            // The high byte is all a picture of this kind shows.
            16 => out.extend(row.iter().step_by(2)),
            _ => out.extend((0..per_row).map(|i| {
                let bit = i * bits;
                (row[bit / 8] >> (8 - bits - bit % 8)) & ((1u8 << bits) - 1)
            })),
        }
    }
    Ok(out)
}

enum Colors {
    Gray,
    Rgb,
    Cmyk,
    /// A sample is a place in a table of colours.
    Indexed(Vec<[u8; 3]>),
}

impl Colors {
    fn read(doc: &Document, space: &Object, depth: usize) -> Option<Self> {
        if let Ok(name) = space.as_name() {
            return match name {
                b"DeviceGray" | b"CalGray" | b"G" => Some(Self::Gray),
                b"DeviceRGB" | b"CalRGB" | b"RGB" => Some(Self::Rgb),
                b"DeviceCMYK" | b"CMYK" => Some(Self::Cmyk),
                _ => None,
            };
        }
        let parts = space.as_array().ok()?;
        let part = |at: usize| doc.dereference(parts.get(at)?).ok().map(|(_, part)| part);
        match part(0)?.as_name().ok()? {
            b"CalGray" => Some(Self::Gray),
            b"CalRGB" => Some(Self::Rgb),
            b"ICCBased" => {
                let profile = &part(1)?.as_stream().ok()?.dict;
                match entry(doc, profile, b"N")?.as_i64().ok()? {
                    1 => Some(Self::Gray),
                    3 => Some(Self::Rgb),
                    4 => Some(Self::Cmyk),
                    _ => None,
                }
            }
            b"Indexed" | b"I" if depth == 0 => {
                let base = Self::read(doc, part(1)?, depth + 1)?;
                let table = match part(3)? {
                    Object::String(bytes, _) => bytes.clone(),
                    Object::Stream(stream) => {
                        unpack(doc, stream, &filters(doc, &stream.dict)).ok()?
                    }
                    _ => return None,
                };
                let table: Vec<[u8; 3]> = table
                    .chunks_exact(base.components())
                    .map(|entry| base.rgb(entry))
                    .collect();
                (!table.is_empty()).then_some(Self::Indexed(table))
            }
            _ => None,
        }
    }

    fn components(&self) -> usize {
        match self {
            Self::Gray | Self::Indexed(_) => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
        }
    }

    fn rgb(&self, sample: &[u8]) -> [u8; 3] {
        match self {
            Self::Gray => [sample[0]; 3],
            Self::Rgb => [sample[0], sample[1], sample[2]],
            Self::Cmyk => {
                let light =
                    |ink: u8| (u16::from(255 - ink) * u16::from(255 - sample[3]) / 255) as u8;
                [light(sample[0]), light(sample[1]), light(sample[2])]
            }
            Self::Indexed(table) => {
                let last = table.len() - 1;
                table[usize::from(sample[0]).min(last)]
            }
        }
    }

    /// The pixels of a grey or a colour PNG, eight bits each.
    fn paint(
        &self,
        mut samples: Vec<u8>,
        bits: usize,
        turned: bool,
        pixels: usize,
    ) -> (Vec<u8>, image::ColorType) {
        if !matches!(self, Self::Indexed(_)) {
            let top = if bits < 8 { (1u16 << bits) - 1 } else { 255 };
            for sample in &mut samples {
                let full = (u16::from(*sample) * (255 / top)) as u8;
                *sample = if turned { 255 - full } else { full };
            }
        }
        match self {
            Self::Gray => (samples, image::ColorType::L8),
            Self::Rgb => (samples, image::ColorType::Rgb8),
            Self::Cmyk | Self::Indexed(_) => {
                let mut out = Vec::with_capacity(pixels * 3);
                for sample in samples.chunks_exact(self.components()) {
                    out.extend(self.rgb(sample));
                }
                (out, image::ColorType::Rgb8)
            }
        }
    }
}
