//! A picture of an icon without a browser: 16, 36 and 56 px, light above dark, at three times the
//! size, with the closest listed icons to its right so the maker can see what it will sit beside.
//!
//! A port of section 7 of the website's reader, `landing/scripts/lib/icon-check.mjs`. The pixels are
//! the same as the reference's; the PNG's compressed bytes may differ.

use super::colour::{js_round, rgb, tile_for, Mode};
use super::measure::{inside, jmax, jmin, js_hypot, parts_of, to_segment, P};
use super::Icon;
use std::io::Write as _;

/// One row of the picture: the icon at three sizes, then the icons it sits beside at 36 px.
pub struct SheetRow<'a> {
    pub icon: &'a Icon,
    pub near: Vec<&'a Icon>,
}

struct Drawn {
    parts: Vec<Vec<P>>,
    stroke: Option<u8>,
    fill: Option<u8>,
}

struct Spot<'a> {
    x: f64,
    /// The tile's side, or 0 for the bare 16 px mark.
    tile_side: f64,
    size: f64,
    line: f64,
    plain: bool,
    marks: &'a [Drawn],
    tile: [f64; 3],
    ink: [f64; 3],
    accents: Vec<[f64; 3]>,
    text: [f64; 3],
}

/// Parchment, the default family, is what the picture shows.
const PARCHMENT: usize = 0;
const GRID: f64 = 16.0;

/// The picture as raw RGB rows: `(width, height, pixels)`.
#[allow(clippy::too_many_lines)] // a port kept in the shape of `check.mjs`, to read beside it
pub fn render(rows: &[SheetRow<'_>], zoom: usize) -> (usize, usize, Vec<u8>) {
    let zoom = zoom.max(1);
    let drawn: Vec<Vec<Vec<Drawn>>> = rows
        .iter()
        .map(|row| {
            std::iter::once(row.icon)
                .chain(row.near.iter().copied())
                .map(|icon| {
                    icon.marks
                        .iter()
                        .map(|m| Drawn {
                            parts: parts_of(&m.d),
                            stroke: m.stroke,
                            fill: m.fill,
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    let across = rows.iter().map(|r| 1 + r.near.len()).max().unwrap_or(1);
    let (width, height) = ((196 + (across - 1) * 52) * zoom, 160 * rows.len() * zoom);
    let mut pixels = vec![0u8; width * height * 3];
    let z = zoom as f64;
    for (r, row) in rows.iter().enumerate() {
        let all: Vec<&Icon> = std::iter::once(row.icon)
            .chain(row.near.iter().copied())
            .collect();
        for (half, mode) in [Mode::Light, Mode::Dark].into_iter().enumerate() {
            let [ground, text] = super::colour::grounds(PARCHMENT, mode);
            let top = (r * 2 + half) * 80;
            let mut spots: Vec<Spot<'_>> = Vec::new();
            for (k, icon) in all.iter().enumerate() {
                let t = tile_for(&icon.color, &icon.accents, PARCHMENT, mode);
                let colours = |x: f64, tile_side: f64, size: f64, line: f64, plain: bool| Spot {
                    x,
                    tile_side,
                    size,
                    line,
                    plain,
                    marks: &drawn[r][k],
                    tile: rgb(&t.tile),
                    ink: rgb(&t.ink),
                    accents: t.accents.iter().map(|a| rgb(a)).collect(),
                    text: rgb(text),
                };
                if k == 0 {
                    spots.push(colours(20.0, 0.0, 16.0, 1.25, true));
                    spots.push(colours(56.0, 36.0, 20.0, 1.25, false));
                    spots.push(colours(112.0, 56.0, 28.0, 1.5, false));
                } else {
                    spots.push(colours(
                        196.0 + (k - 1) as f64 * 52.0,
                        36.0,
                        20.0,
                        1.25,
                        false,
                    ));
                }
            }
            let ground = rgb(ground);
            for py in top * zoom..(top + 80) * zoom {
                for px in 0..width {
                    let (x, y) = ((px as f64 + 0.5) / z, (py as f64 + 0.5) / z - top as f64);
                    let mut color = ground;
                    for s in &spots {
                        if x < s.x - 2.0 || x > s.x + jmax(s.tile_side, s.size) + 2.0 {
                            continue;
                        }
                        if s.tile_side != 0.0 {
                            let dx = (x - s.x - s.tile_side / 2.0).abs() - s.tile_side / 2.0 + 6.0;
                            let dy = (y - 40.0).abs() - s.tile_side / 2.0 + 6.0;
                            if js_hypot(&[jmax(dx, 0.0), jmax(dy, 0.0)]) + jmin(jmax(dx, dy), 0.0)
                                <= 6.0
                            {
                                color = s.tile;
                            }
                        }
                        let ox = if s.tile_side != 0.0 {
                            s.x + (s.tile_side - s.size) / 2.0
                        } else {
                            s.x
                        };
                        let oy = 40.0 - s.size / 2.0;
                        let unit = s.size / GRID;
                        let (gx, gy) = ((x - ox) / unit, (y - oy) / unit);
                        if gx < -1.0 || gy < -1.0 || gx > 17.0 || gy > 17.0 {
                            continue;
                        }
                        let look = |index: u8| {
                            if s.plain {
                                s.text
                            } else if index > 0 {
                                s.accents.get(index as usize - 1).copied().unwrap_or(s.ink)
                            } else {
                                s.ink
                            }
                        };
                        for m in s.marks {
                            if let Some(fill) = m.fill {
                                if inside(gx, gy, &m.parts) {
                                    color = look(fill);
                                }
                            }
                            if let Some(stroke) = m.stroke {
                                let mut near = 99.0f64;
                                for p in &m.parts {
                                    let start = if p.len() > 1 { 1 } else { 0 };
                                    for k in start..p.len() {
                                        near = jmin(
                                            near,
                                            to_segment(gx, gy, p[k.saturating_sub(1)], p[k]),
                                        );
                                    }
                                }
                                let cover =
                                    jmax(0.0, jmin(1.0, (s.line / 2.0 - near * unit) * z + 0.5));
                                let over = look(stroke);
                                color =
                                    [0, 1, 2].map(|i| color[i] * (1.0 - cover) + over[i] * cover);
                            }
                        }
                    }
                    let at = (py * width + px) * 3;
                    for i in 0..3 {
                        let v = js_round(color[i] * 255.0);
                        pixels[at + i] = if v.is_finite() {
                            v.clamp(0.0, 255.0) as u8
                        } else {
                            0
                        };
                    }
                }
            }
        }
    }
    (width, height, pixels)
}

/// The picture as a PNG.
pub fn sheet(rows: &[SheetRow<'_>], zoom: usize) -> Vec<u8> {
    let (width, height, pixels) = render(rows, zoom);
    png(width, height, &pixels)
}

/// One icon alone, as a PNG at three times the size.
pub fn sheet_of(icon: &Icon) -> Vec<u8> {
    sheet(
        &[SheetRow {
            icon,
            near: Vec::new(),
        }],
        3,
    )
}

fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    for (n, slot) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    table
}

/// The CRC a PNG chunk carries, over its kind and data.
pub(crate) fn crc(table: &[u32; 256], bytes: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in bytes {
        c = table[((c ^ b as u32) & 255) as usize] ^ (c >> 8);
    }
    c ^ 0xffff_ffff
}

/// An 8 bit RGB PNG with no filter.
pub fn png(width: usize, height: usize, pixels: &[u8]) -> Vec<u8> {
    let table = crc_table();
    let chunk = |out: &mut Vec<u8>, kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = Vec::with_capacity(kind.len() + data.len());
        body.extend_from_slice(kind);
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc(&table, &body).to_be_bytes());
    };
    let mut head = Vec::with_capacity(13);
    head.extend_from_slice(&(width as u32).to_be_bytes());
    head.extend_from_slice(&(height as u32).to_be_bytes());
    head.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut rows = Vec::with_capacity((width * 3 + 1) * height);
    for y in 0..height {
        rows.push(0);
        rows.extend_from_slice(&pixels[y * width * 3..(y + 1) * width * 3]);
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    // Writing to memory cannot fail.
    let _ = encoder.write_all(&rows);
    let data = encoder.finish().unwrap_or_default();
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    chunk(&mut out, b"IHDR", &head);
    chunk(&mut out, b"IDAT", &data);
    chunk(&mut out, b"IEND", &[]);
    out
}
