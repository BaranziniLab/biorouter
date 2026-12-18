//! The drawing at 16 px (how much ink, what closes up, how heavy it is) and likeness to Biorouter's
//! own signs and icons. A port of sections 2 (flattening), 4 and 5 of the website's reader,
//! `landing/scripts/lib/icon-check.mjs`, number for number: every comparison the reference makes is
//! made here on the same `f64` values in the same order, so both readers give one verdict.
//!
//! Two things are faster here than in the reference and give the same answers. The 16 px grid is
//! 64 samples a side, so each row is one `u64` and the opening that finds closed gaps is a few
//! shifts. And a reference's points sit in a dense grid of cells with a mask of the cells that have
//! any point within reach, so a point with nothing near is a miss without a search.

use super::colour::js_round;
use super::read::{read_path, Cmd};
use super::Icon;
use once_cell::sync::{Lazy, OnceCell};
use std::f64::consts::PI;

pub(crate) type P = [f64; 2];

/// Screen pixels, at 16 and 20 px.
pub(crate) const LINE: f64 = 1.25;
/// Points per curve.
const FLAT: usize = 14;

/// `Math.hypot` as V8 computes it: scaled by the largest value, with a compensated sum. Using the
/// same arithmetic keeps a distance that lands exactly on a limit on the same side of it.
pub(crate) fn js_hypot(values: &[f64]) -> f64 {
    let mut max = 0.0f64;
    let mut nan = false;
    for v in values {
        let a = v.abs();
        if a == f64::INFINITY {
            return f64::INFINITY;
        }
        if a.is_nan() {
            nan = true;
        } else if a > max {
            max = a;
        }
    }
    if nan {
        return f64::NAN;
    }
    if max == 0.0 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut compensation = 0.0f64;
    for v in values {
        let n = v.abs() / max;
        let summand = n * n - compensation;
        let preliminary = sum + summand;
        compensation = (preliminary - sum) - summand;
        sum = preliminary;
    }
    sum.sqrt() * max
}

fn hypot2(x: f64, y: f64) -> f64 {
    js_hypot(&[x, y])
}

// ---------------------------------------------------------------------------------------------
// Work. Each loop that grows with the drawing adds what it did, once a call, so a test can hold the
// reader to its cost bound without a clock (see `tests::the_reader_stays_inside_its_cost_bound`).
// ---------------------------------------------------------------------------------------------

thread_local! {
    static WORK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Adds `n` units of work on this thread.
pub(crate) fn work(n: u64) {
    WORK.with(|w| w.set(w.get().saturating_add(n)));
}

/// The units of work this thread did since the last call, and starts again from zero.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn take_work() -> u64 {
    WORK.with(|w| w.replace(0))
}

/// `Math.max` of two numbers: NaN if either is (Rust's `max` drops a NaN).
pub(crate) fn jmax(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// `Math.min` of two numbers: NaN if either is.
pub(crate) fn jmin(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

// ---------------------------------------------------------------------------------------------
// Flattening: every sub-path as a list of points.
// ---------------------------------------------------------------------------------------------

/// An SVG arc as points (the endpoint form of the specification, F.6.5).
#[allow(clippy::too_many_arguments)]
fn arc_points(
    x1: f64,
    y1: f64,
    rx0: f64,
    ry0: f64,
    turn: f64,
    large: f64,
    sweep: f64,
    x2: f64,
    y2: f64,
) -> Vec<P> {
    if rx0 == 0.0 || rx0.is_nan() || ry0 == 0.0 || ry0.is_nan() || (x1 == x2 && y1 == y2) {
        return vec![[x2, y2]];
    }
    let angle = (turn * PI) / 180.0;
    let (sin, cos) = (js::sin(angle), js::cos(angle));
    let (dx, dy) = ((x1 - x2) / 2.0, (y1 - y2) / 2.0);
    let (px, py) = (cos * dx + sin * dy, cos * dy - sin * dx);
    let grow = jmax(1.0, (px / rx0) * (px / rx0) + (py / ry0) * (py / ry0)).sqrt();
    let (rx, ry) = (rx0 * grow, ry0 * grow);
    let sq = |v: f64| v * v;
    let under = sq(rx * ry) - sq(rx * py) - sq(ry * px);
    let k = (if large == sweep { -1.0 } else { 1.0 })
        * jmax(0.0, under / (sq(rx * py) + sq(ry * px))).sqrt();
    let (cx, cy) = ((k * rx * py) / ry, (-k * ry * px) / rx);
    let a = js::atan2((py - cy) / ry, (px - cx) / rx);
    let b = js::atan2((-py - cy) / ry, (-px - cx) / rx);
    let mut by = b - a;
    if sweep != 0.0 && by < 0.0 {
        by += 2.0 * PI;
    }
    if sweep == 0.0 && by > 0.0 {
        by -= 2.0 * PI;
    }
    // `Array.from({length: NaN})` is empty: an arc whose numbers fail draws nothing.
    let steps = jmax(2.0, ((by.abs() / PI) * FLAT as f64).ceil());
    if !steps.is_finite() {
        return Vec::new();
    }
    let steps = steps as usize;
    // A call to sin, cos or atan2 costs about eight units: two a point, four for the arc.
    work(16 * steps as u64 + 32);
    (0..steps)
        .map(|i| {
            let t = a + (by * (i + 1) as f64) / steps as f64;
            let (ex, ey) = (rx * js::cos(t) + cx, ry * js::sin(t) + cy);
            [
                cos * ex - sin * ey + (x1 + x2) / 2.0,
                sin * ex + cos * ey + (y1 + y2) / 2.0,
            ]
        })
        .collect()
}

/// Every sub-path of a cleaned path as points; a refusal if any point is not a plain finite number.
pub(crate) fn flatten(path: &[Cmd]) -> Result<Vec<Vec<P>>, String> {
    let mut parts: Vec<(Vec<P>, bool)> = Vec::new();
    for c in path {
        if let Cmd::M(x, y) = *c {
            parts.push((vec![[x, y]], false));
            continue;
        }
        // After Z a path may go on from where that part began.
        match parts.last() {
            Some((part, true)) => {
                let first = part[0];
                parts.push((vec![first], false));
            }
            Some(_) => {}
            None => return Err("Start every path with M.".into()),
        }
        let (part, closed) = parts.last_mut().expect("a part was pushed");
        let here = *part.last().expect("a part has its first point");
        match *c {
            Cmd::M(..) => unreachable!(),
            Cmd::Z => {
                let first = part[0];
                part.push(first);
                *closed = true;
            }
            Cmd::L(x, y) => part.push([x, y]),
            Cmd::A([rx, ry, turn, large, sweep, x, y]) => part.extend(arc_points(
                here[0], here[1], rx, ry, turn, large, sweep, x, y,
            )),
            Cmd::C(v) => {
                for i in 1..=FLAT {
                    let t = i as f64 / FLAT as f64;
                    let u = 1.0 - t;
                    let at = |k: usize| {
                        u.powf(3.0) * here[k]
                            + 3.0 * u * u * t * v[k]
                            + 3.0 * u * t * t * v[2 + k]
                            + t.powf(3.0) * v[4 + k]
                    };
                    part.push([at(0), at(1)]);
                }
            }
            Cmd::Q(v) => {
                for i in 1..=FLAT {
                    let t = i as f64 / FLAT as f64;
                    let u = 1.0 - t;
                    let at = |k: usize| u * u * here[k] + 2.0 * u * t * v[k] + t * t * v[2 + k];
                    part.push([at(0), at(1)]);
                }
            }
        }
    }
    work(parts.iter().map(|(part, _)| part.len() as u64).sum());
    // Whatever went in, nothing that is not a plain finite number comes out.
    if parts
        .iter()
        .any(|(part, _)| part.iter().any(|p| !p[0].is_finite() || !p[1].is_finite()))
    {
        return Err("A path stops making sense: one of its curves cannot be drawn.".into());
    }
    Ok(parts.into_iter().map(|(part, _)| part).collect())
}

/// The points of a wire path, as the checks see it.
pub(crate) fn parts_of(d: &str) -> Vec<Vec<P>> {
    read_path(d)
        .and_then(|path| flatten(&path))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// The drawing at 16 px.
// ---------------------------------------------------------------------------------------------

/// One mark as the measures see it.
pub(crate) struct Drawn {
    pub parts: Vec<Vec<P>>,
    pub stroke: Option<u8>,
    pub fill: Option<u8>,
}

pub(crate) fn to_segment(px: f64, py: f64, a: P, b: P) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx * dx + dy * dy;
    let len = if len == 0.0 || len.is_nan() { 1.0 } else { len };
    let t = jmax(0.0, jmin(1.0, ((px - a[0]) * dx + (py - a[1]) * dy) / len));
    hypot2(px - a[0] - t * dx, py - a[1] - t * dy)
}

/// Even-odd is enough here: it only weighs a fill, the page draws it.
pub(crate) fn inside(px: f64, py: f64, parts: &[Vec<P>]) -> bool {
    let mut hit = false;
    for part in parts {
        let n = part.len();
        let mut j = n.wrapping_sub(1);
        for i in 0..n {
            let (a, b) = (part[i], part[j]);
            if (a[1] > py) != (b[1] > py)
                && px < ((b[0] - a[0]) * (py - a[1])) / (b[1] - a[1]) + a[0]
            {
                hit = !hit;
            }
            j = i;
        }
    }
    hit
}

/// Samples per unit, each way.
const STEP: f64 = 4.0;
/// Samples a side: 16 units at four a unit, one `u64` a row.
const SIDE: usize = 64;

pub(crate) struct Weight {
    pub closed: f64,
    pub black: f64,
    pub solid: f64,
    /// The solid area each mark adds, in square units.
    pub own: Vec<f64>,
}

/// Bits a disc of radius 2 samples covers on each row, from row -2 to row 2.
const DISC: [(i32, u32); 5] = [(-2, 0), (-1, 1), (0, 2), (1, 1), (2, 0)];

/// Ink at 16 px, sampled four times a unit. Each line is stamped where it lies, so the cost follows
/// the drawing.
#[allow(clippy::too_many_lines)] // a port kept in the shape of `check.mjs`, to read beside it
pub(crate) fn weigh(marks: &[Drawn]) -> Weight {
    let mut ink = [0u64; SIDE];
    let mut solid_at = [0u64; SIDE];
    let mut own = Vec::with_capacity(marks.len());
    let r = LINE / 2.0;
    let side = SIDE as i64;
    let mut xs: Vec<f64> = Vec::new();
    let mut done = (SIDE * SIDE * 12) as u64;
    for m in marks {
        let mut filled = 0usize;
        if m.fill.is_some() {
            done += (SIDE * m.parts.iter().map(Vec::len).sum::<usize>()) as u64;
            // Scan lines, even-odd over every part of the mark, as `inside` does.
            for j in 0..SIDE {
                let y = (j as f64 + 0.5) / STEP;
                xs.clear();
                for part in &m.parts {
                    let n = part.len();
                    let mut k = n.wrapping_sub(1);
                    for i in 0..n {
                        let (a, b) = (part[i], part[k]);
                        if (a[1] > y) != (b[1] > y) {
                            xs.push(((b[0] - a[0]) * (y - a[1])) / (b[1] - a[1]) + a[0]);
                        }
                        k = i;
                    }
                }
                xs.sort_by(|p, q| p.partial_cmp(q).unwrap_or(std::cmp::Ordering::Equal));
                let mut t = 0;
                while t + 1 < xs.len() {
                    let first = (xs[t] * STEP - 0.5).ceil().max(0.0);
                    let mut i = if first.is_finite() {
                        first as i64
                    } else {
                        side
                    };
                    while i < side && (i as f64 + 0.5) / STEP < xs[t + 1] {
                        let bit = 1u64 << i;
                        if solid_at[j] & bit == 0 {
                            filled += 1;
                        }
                        solid_at[j] |= bit;
                        ink[j] |= bit;
                        i += 1;
                    }
                    t += 2;
                }
            }
        }
        own.push(filled as f64 / (STEP * STEP));
        done += filled as u64;
        if m.stroke.is_none() {
            continue;
        }
        for p in &m.parts {
            let start = if p.len() > 1 { 1 } else { 0 };
            for k in start..p.len() {
                let (a, b) = (p[k.saturating_sub(1)], p[k]);
                let lo = |v: f64| ((v - r) * STEP).floor().max(0.0) as i64;
                let hi = |v: f64| (((v + r) * STEP).ceil().min((SIDE - 1) as f64)) as i64;
                let (i0, i1) = (lo(a[0].min(b[0])), hi(a[0].max(b[0])));
                let (j0, j1) = (lo(a[1].min(b[1])), hi(a[1].max(b[1])));
                done += ((i1 - i0 + 1).max(0) * (j1 - j0 + 1).max(0)) as u64 + 1;
                for j in j0..=j1 {
                    for i in i0..=i1 {
                        let bit = 1u64 << i;
                        if ink[j as usize] & bit == 0
                            && to_segment((i as f64 + 0.5) / STEP, (j as f64 + 0.5) / STEP, a, b)
                                <= r
                        {
                            ink[j as usize] |= bit;
                        }
                    }
                }
            }
        }
    }
    // A gap is lost at 16 px when no 1 px disc fits in it: open the ground with that disc and count
    // what does not come back. Sharp corners always lose a little, which the limit allows for.
    let row = |grid: &[u64; SIDE], j: i64, outside: u64| {
        if j < 0 || j >= side {
            outside
        } else {
            grid[j as usize]
        }
    };
    // Spread a row by `r` samples each way; `fill` is what lies beyond the edge (0 or all ones).
    let spread = |x: u64, r: u32, fill: bool| {
        let mut out = x;
        for a in 1..=r {
            let (down, up) = if fill {
                ((x >> a) | (!0u64 << (64 - a)), (x << a) | ((1u64 << a) - 1))
            } else {
                (x >> a, x << a)
            };
            out |= down | up;
        }
        out
    };
    let mut eroded = [0u64; SIDE];
    for j in 0..side {
        let mut near = 0u64;
        for (b, r) in DISC {
            near |= spread(row(&ink, j + b as i64, 0), r, false);
        }
        eroded[j as usize] = !near;
    }
    let mut closed = 0u32;
    let mut black = 0u32;
    let mut solid = 0u32;
    for j in 0..side {
        let mut opened = 0u64;
        for (b, r) in DISC {
            opened |= spread(row(&eroded, j + b as i64, !0u64), r, true);
        }
        let ink_row = ink[j as usize];
        solid += solid_at[j as usize].count_ones();
        black += ink_row.count_ones();
        closed += (!ink_row & !opened).count_ones();
    }
    work(done);
    let unit = STEP * STEP;
    Weight {
        closed: closed as f64 / unit,
        black: black as f64 / unit,
        solid: solid as f64 / unit,
        own,
    }
}

// ---------------------------------------------------------------------------------------------
// Likeness.
// ---------------------------------------------------------------------------------------------

const OUTLINE_POINTS: f64 = 160.0;

fn length_of(part: &[P]) -> f64 {
    let mut sum = 0.0;
    for i in 1..part.len() {
        sum += hypot2(part[i][0] - part[i - 1][0], part[i][1] - part[i - 1][1]);
    }
    sum
}

/// Evenly spaced points along every line, stretched to fill one square: a slim lock is a lock. A
/// dot is the small ring it draws.
pub(crate) fn outline(parts: &[&Vec<P>]) -> Vec<P> {
    let lines: Vec<(std::borrow::Cow<'_, [P]>, f64)> = parts
        .iter()
        .map(|part| {
            let length = length_of(part);
            if length >= LINE / 4.0 {
                return (std::borrow::Cow::Borrowed(part.as_slice()), length);
            }
            let n = part.len() as f64;
            let (mut cx, mut cy) = (0.0, 0.0);
            for p in part.iter() {
                cx += p[0] / n;
                cy += p[1] / n;
            }
            let dot: Vec<P> = (0..9)
                .map(|k| {
                    let angle = (k as f64 * PI) / 4.0;
                    [
                        cx + (LINE / 2.0) * js::cos(angle),
                        cy + (LINE / 2.0) * js::sin(angle),
                    ]
                })
                .collect();
            (std::borrow::Cow::Owned(dot), PI * LINE)
        })
        .collect();
    let mut total = 0.0;
    for (_, length) in &lines {
        total += *length;
    }
    if total == 0.0 || total.is_nan() {
        return Vec::new();
    }
    let spacing = total / OUTLINE_POINTS;
    let mut points: Vec<P> = Vec::with_capacity(OUTLINE_POINTS as usize + 16);
    for (part, _) in &lines {
        if part.len() == 1 {
            points.push(part[0]);
        }
        for i in 1..part.len() {
            let (a, b) = (part[i - 1], part[i]);
            let steps = js_round(hypot2(b[0] - a[0], b[1] - a[1]) / spacing).max(1.0) as usize;
            for k in 0..steps {
                points.push([
                    a[0] + ((b[0] - a[0]) * k as f64) / steps as f64,
                    a[1] + ((b[1] - a[1]) * k as f64) / steps as f64,
                ]);
            }
        }
    }
    let (mut x0, mut x1, mut y0, mut y1) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for &[x, y] in &points {
        x0 = x0.min(x);
        x1 = x1.max(x);
        y0 = y0.min(y);
        y1 = y1.max(y);
    }
    let long = (x1 - x0).max(y1 - y0);
    let long = if long == 0.0 || long.is_nan() {
        1.0
    } else {
        long
    };
    // A thin drawing stays thin.
    let (w, h) = ((x1 - x0).max(long / 2.0), (y1 - y0).max(long / 2.0));
    work((points.len() + lines.iter().map(|(part, _)| part.len()).sum::<usize>()) as u64);
    points
        .iter()
        .map(|&[x, y]| [(x - (x0 + x1) / 2.0) / w, (y - (y0 + y1) / 2.0) / h])
        .collect()
}

/// The outline of an icon's marks, for "which listed icon is closest".
pub fn outline_of(icon: &Icon) -> Vec<[f64; 2]> {
    let parts: Vec<Vec<P>> = icon.marks.iter().flat_map(|m| parts_of(&m.d)).collect();
    outline(&parts.iter().collect::<Vec<_>>())
}

/// How far apart two outlines are where they differ most, leaving out the worst tenth: 0 is the
/// same.
pub fn unlike(a: &[[f64; 2]], b: &[[f64; 2]]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return f64::INFINITY;
    }
    let one = |from: &[P], to: &[P]| {
        let mut far: Vec<f64> = from
            .iter()
            .map(|p| {
                to.iter()
                    .map(|q| (p[0] - q[0]) * (p[0] - q[0]) + (p[1] - q[1]) * (p[1] - q[1]))
                    .fold(f64::INFINITY, f64::min)
            })
            .collect();
        far.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        far[(far.len() as f64 * 0.9).floor() as usize].sqrt()
    };
    one(a, b).max(one(b, a))
}

/// Buckets for the nearest-point search, in the stretched square.
const CELL: f64 = 0.035;

fn cell_of(v: f64) -> i64 {
    let c = (v / CELL).floor();
    if c.is_finite() {
        c as i64 + 64
    } else {
        i64::MIN / 4
    }
}

/// An outline's points in a dense grid of cells, so "is any point within `near`" looks at a few
/// cells only.
pub(crate) struct Grid {
    x0: i64,
    y0: i64,
    nx: i64,
    ny: i64,
    /// Where each cell's points start in `points`; one more entry than cells.
    start: Vec<u32>,
    points: Vec<P>,
    /// For one reach: whether any point lies within that many cells, over the grid grown by it.
    reach: Option<(i64, Vec<bool>)>,
}

impl Grid {
    fn new(points: &[P]) -> Grid {
        let (mut x0, mut x1, mut y0, mut y1) = (i64::MAX, i64::MIN, i64::MAX, i64::MIN);
        for &[x, y] in points {
            let (ix, iy) = (cell_of(x), cell_of(y));
            x0 = x0.min(ix);
            x1 = x1.max(ix);
            y0 = y0.min(iy);
            y1 = y1.max(iy);
        }
        if points.is_empty() || x1 - x0 > 4096 || y1 - y0 > 4096 {
            // Outlines live in the unit square; anything else has no grid and only linear search.
            return Grid {
                x0: 0,
                y0: 0,
                nx: 0,
                ny: 0,
                start: vec![0],
                points: points.to_vec(),
                reach: None,
            };
        }
        let (nx, ny) = (x1 - x0 + 1, y1 - y0 + 1);
        let cells = (nx * ny) as usize;
        work((cells + 2 * points.len()) as u64);
        let index = |p: &P| ((cell_of(p[0]) - x0) * ny + (cell_of(p[1]) - y0)) as usize;
        let mut count = vec![0u32; cells + 1];
        for p in points {
            count[index(p) + 1] += 1;
        }
        for i in 0..cells {
            count[i + 1] += count[i];
        }
        let mut fill = count.clone();
        let mut sorted = vec![[0.0, 0.0]; points.len()];
        for p in points {
            let c = index(p);
            sorted[fill[c] as usize] = *p;
            fill[c] += 1;
        }
        Grid {
            x0,
            y0,
            nx,
            ny,
            start: count,
            points: sorted,
            reach: None,
        }
    }

    /// The same grid, with the mask of cells that have a point within `reach` cells.
    fn with_reach(mut self, reach: i64) -> Grid {
        if self.nx == 0 {
            return self;
        }
        let (wx, wy) = (self.nx + 2 * reach, self.ny + 2 * reach);
        let mut mask = vec![false; (wx * wy) as usize];
        let mut done = (wx * wy) as u64;
        for cx in 0..self.nx {
            for cy in 0..self.ny {
                if self.cell(cx + self.x0, cy + self.y0).is_empty() {
                    continue;
                }
                done += ((2 * reach + 1) * (2 * reach + 1)) as u64;
                for gx in cx..=cx + 2 * reach {
                    for gy in cy..=cy + 2 * reach {
                        mask[(gx * wy + gy) as usize] = true;
                    }
                }
            }
        }
        work(done);
        self.reach = Some((reach, mask));
        self
    }

    fn cell(&self, ix: i64, iy: i64) -> &[P] {
        let (cx, cy) = (ix - self.x0, iy - self.y0);
        if cx < 0 || cy < 0 || cx >= self.nx || cy >= self.ny {
            return &[];
        }
        let c = (cx * self.ny + cy) as usize;
        &self.points[self.start[c] as usize..self.start[c + 1] as usize]
    }

    /// Whether any point lies within `reach` cells of a cell, when the mask answers it.
    fn maybe_near(&self, ix: i64, iy: i64, reach: i64) -> bool {
        match &self.reach {
            Some((r, mask)) if *r == reach => {
                let wy = self.ny + 2 * reach;
                let (gx, gy) = (ix - self.x0 + reach, iy - self.y0 + reach);
                if gx < 0 || gy < 0 || gx >= self.nx + 2 * reach || gy >= wy {
                    return false;
                }
                mask[(gx * wy + gy) as usize]
            }
            _ => true,
        }
    }

    /// Whether a point lies nearer than `limit` (squared); `done` counts the cells and points looked at.
    fn any_within(&self, x: f64, y: f64, reach: i64, limit: f64, done: &mut u64) -> bool {
        if self.nx == 0 {
            *done += self.points.len() as u64;
            return self
                .points
                .iter()
                .any(|q| (x - q[0]) * (x - q[0]) + (y - q[1]) * (y - q[1]) < limit);
        }
        let (ix, iy) = (cell_of(x), cell_of(y));
        *done += 1;
        if !self.maybe_near(ix, iy, reach) {
            return false;
        }
        for dx in -reach..=reach {
            for dy in -reach..=reach {
                let cell = self.cell(ix + dx, iy + dy);
                *done += 1 + cell.len() as u64;
                for q in cell {
                    if (x - q[0]) * (x - q[0]) + (y - q[1]) * (y - q[1]) < limit {
                        return true;
                    }
                }
            }
        }
        false
    }
}

fn reach_of(near: f64) -> i64 {
    (near / CELL).ceil() as i64
}

/// At least `keep` of the points of `from` have a neighbour in `grid` nearer than `near`.
fn close_to(from: &[P], grid: &Grid, near: f64, keep: f64) -> bool {
    let n = from.len() as i64;
    let allowed = n - (from.len() as f64 * keep).floor() as i64 - 1;
    let reach = reach_of(near);
    let limit = near * near;
    let mut missed = 0i64;
    let mut done = 0u64;
    let mut close = true;
    for &[x, y] in from {
        if !grid.any_within(x, y, reach, limit, &mut done) {
            missed += 1;
            if missed > allowed {
                close = false;
                break;
            }
        }
    }
    work(done);
    close
}

/// Where a reference is looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    /// In the whole drawing only.
    Whole,
    /// Also in every group of its parts that carries half its length.
    Parts,
    /// Also with an enclosing frame taken away.
    Framed,
}

/// A drawing the reader compares against: a sign every reader refuses, one of Biorouter's own
/// icons, or a listed icon.
pub struct Reference {
    /// What the drawing looks like, as the sentence says it.
    pub name: String,
    /// The item it is, for Biorouter's own and listed icons: a copy is fine for that item.
    pub self_id: Option<String>,
    shape: Vec<P>,
    grid: Grid,
    near: f64,
    keep: f64,
    whole: f64,
    look: Look,
}

impl Reference {
    pub(crate) fn new(
        name: String,
        parts: &[Vec<P>],
        near: f64,
        self_id: Option<String>,
        keep: f64,
        look: Look,
    ) -> Reference {
        let shape = outline(&parts.iter().collect::<Vec<_>>());
        let grid = Grid::new(&shape).with_reach(reach_of(near));
        // Every part of a sign must be in the drawing (the ! of a warning, the hand of a clock),
        // while the drawing may carry a little of its own: so the sign's side asks more.
        let whole = if self_id.is_none() { 0.97 } else { keep };
        Reference {
            name,
            self_id,
            shape,
            grid,
            near,
            keep,
            whole,
            look,
        }
    }

    /// A reference made from an accepted icon: one of Biorouter's own, or a listed one.
    pub fn from_icon(name: String, icon: &Icon, self_id: Option<String>) -> Reference {
        let parts: Vec<Vec<P>> = icon.marks.iter().flat_map(|m| parts_of(&m.d)).collect();
        Reference::new(name, &parts, 0.035, self_id, 0.9, Look::Whole)
    }

    /// The reference's outline, for "which listed icon is closest".
    pub fn outline(&self) -> &[[f64; 2]] {
        &self.shape
    }
}

impl std::fmt::Debug for Reference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reference")
            .field("name", &self.name)
            .field("self_id", &self.self_id)
            .finish_non_exhaustive()
    }
}

// On a 24 unit grid, as Lucide draws them (components/icons/app-icons.tsx); only the shape matters.
const FRAME: &str = "M5 3H19A2 2 0 0 1 21 5V19A2 2 0 0 1 19 21H5A2 2 0 0 1 3 19V5A2 2 0 0 1 5 3Z";
const RING: &str = "M3 12a9 9 0 1 1 18 0a9 9 0 1 1-18 0Z";
const LOCK_BODY: &str =
    "M5 11H19A2 2 0 0 1 21 13V20A2 2 0 0 1 19 22H5A2 2 0 0 1 3 20V13A2 2 0 0 1 5 11Z";

/// Each sign: its name, its lines, how near counts, the share of points that must agree, and where
/// it is looked for. A tick on a clipboard is a checklist, so the state marks are never looked for
/// in a frame; a lock on a card is still a lock.
#[allow(clippy::type_complexity)]
const SIGNS: &[(&str, &[&str], f64, f64, Look)] = &[
    // What Biorouter says about an item: the lock above all, then a state.
    ("the Private lock", &[LOCK_BODY, "M7 11V7a5 5 0 0 1 10 0v4"], 0.08, 0.9, Look::Framed),
    ("the Private lock", &["M12 22a6.5 6.5 0 1 0 0-13a6.5 6.5 0 1 0 0 13Z", "M8 10.5V8a4 4 0 0 1 8 0v2.5"], 0.08, 0.9, Look::Framed),
    ("the Private lock", &[LOCK_BODY, "M7 11V7a5 5 0 0 1 9.9-1"], 0.08, 0.9, Look::Framed),
    ("the Private lock", &[LOCK_BODY, "M7 11V7a5 5 0 0 1 10 0v4", "M12 15v3"], 0.08, 0.9, Look::Framed),
    (
        "the Private lock",
        &["M12 2.5L20 5.5V12C20 17 16.5 20 12 21.5C7.5 20 4 17 4 12V5.5Z", "M12 8.5a2 2 0 1 0 0 4a2 2 0 1 0 0-4Z", "M12 12.5v3"],
        0.055,
        0.95,
        Look::Framed,
    ),
    ("the warning mark", &["m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3", "M12 9v4", "M12 17h.01"], 0.08, 0.9, Look::Framed),
    ("the warning mark", &["M8 2h8l6 6v8l-6 6H8l-6-6V8Z", "M12 8v4", "M12 16h.01"], 0.05, 0.95, Look::Whole),
    ("the failed mark", &[FRAME, "m15 9-6 6", "m9 9 6 6"], 0.05, 0.9, Look::Whole),
    ("the failed mark", &[RING, "m15 9-6 6", "m9 9 6 6"], 0.05, 0.9, Look::Whole),
    ("the failed mark", &["M18 6 6 18", "m6 6 12 12"], 0.06, 0.95, Look::Parts),
    ("the done mark", &[FRAME, "m9 12 2 2 4-4"], 0.05, 0.9, Look::Whole),
    ("the done mark", &[RING, "m9 12 2 2 4-4"], 0.05, 0.9, Look::Whole),
    ("the done mark", &["M20 6 9 17l-5-5"], 0.06, 0.95, Look::Parts),
    ("the attention mark", &[FRAME, "M12 8v4", "M12 16h.01"], 0.05, 0.95, Look::Whole),
    ("the attention mark", &[RING, "M12 8v4", "M12 16h.01"], 0.05, 0.95, Look::Whole),
    ("the attention mark", &["M12 4v10", "M12 19.5h.01"], 0.06, 0.95, Look::Parts),
    ("the information mark", &[FRAME, "M12 16v-4", "M12 8h.01"], 0.05, 0.95, Look::Whole),
    ("the information mark", &[RING, "M12 16v-4", "M12 8h.01"], 0.05, 0.95, Look::Whole),
    ("the information mark", &["M12 10v10", "M12 4.5h.01"], 0.06, 0.95, Look::Parts),
    // What Biorouter draws for "a skill", "an extension" and "a workflow" with no icon of its own.
    (
        "the mark of any skill",
        &["M7.5 3.5h9a4 4 0 0 1 4 4v9a4 4 0 0 1-4 4h-9a4 4 0 0 1-4-4v-9a4 4 0 0 1 4-4Z", "M12.75 7 9 12.5h6L11.25 17"],
        0.035,
        0.9,
        Look::Whole,
    ),
    (
        "the mark of any extension",
        &["M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z"],
        0.035,
        0.9,
        Look::Whole,
    ),
    (
        "the mark of any workflow",
        &[
            "M4 2.25h4A1.75 1.75 0 0 1 9.75 4v4A1.75 1.75 0 0 1 8 9.75H4A1.75 1.75 0 0 1 2.25 8V4A1.75 1.75 0 0 1 4 2.25Z",
            "M16 2.25h4A1.75 1.75 0 0 1 21.75 4v4A1.75 1.75 0 0 1 20 9.75h-4A1.75 1.75 0 0 1 14.25 8V4A1.75 1.75 0 0 1 16 2.25Z",
            "M16 14.25h4A1.75 1.75 0 0 1 21.75 16v4A1.75 1.75 0 0 1 20 21.75h-4A1.75 1.75 0 0 1 14.25 20v-4A1.75 1.75 0 0 1 16 14.25Z",
            "M9.75 6h4.5M18 9.75v4.5",
        ],
        0.035,
        0.9,
        Look::Whole,
    ),
    // Biorouter's own mark: a B, or B and R, over its two bars.
    (
        "the Biorouter mark",
        &["M6 3.75V17.25M6 3.75H12A3 3 0 0 1 12 9.75H6M6 9.75H12.75A3.75 3.75 0 0 1 12.75 17.25H6", "M4.5 21H12", "M13.5 21H19.5"],
        0.07,
        0.9,
        Look::Framed,
    ),
    (
        "the Biorouter mark",
        &["M6 3.75V16.5M6 3.75H12A3 3 0 0 1 12 9.75H6M6 9.75H12.75A3.375 3.375 0 0 1 12.75 16.5H6", "M4.5 19.5H12V21.75H4.5Z", "M13.5 19.5H19.5V21.75H13.5Z"],
        0.07,
        0.9,
        Look::Framed,
    ),
    (
        "the Biorouter mark",
        &[
            "M3.75 4.5V18M3.75 4.5H7.8A2.55 2.55 0 0 1 7.8 9.6H3.75M3.75 9.6H8.25A2.7 2.7 0 0 1 8.25 18H3.75",
            "M13.5 4.5V18M13.5 4.5H17.55A2.55 2.55 0 0 1 17.55 10.5H13.5M16.5 10.5L20.25 18",
            "M3.75 21H10.5",
            "M13.5 21H20.25",
        ],
        0.07,
        0.9,
        Look::Framed,
    ),
    // Stock signs every app wears for itself. They say "software", not the work.
    (
        "a robot, a stock sign",
        &["M12 8V4H8", "M6 8h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2Z", "M2 14h2M20 14h2M15 13v2M9 13v2"],
        0.06,
        0.95,
        Look::Parts,
    ),
    (
        "a robot, a stock sign",
        &["M6 7.5h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2Z", "M12 7.5V3.75", "M9 12.75h.01M15 12.75h.01", "M9 16.5h6"],
        0.06,
        0.95,
        Look::Parts,
    ),
    (
        "a robot, a stock sign",
        &["M6 9h12a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2Z", "M12 9V5", "M9 14h.01M15 14h.01"],
        0.06,
        0.9,
        Look::Framed,
    ),
    ("a sparkle, a stock sign", &["M12 3l2.25 6.75L21 12l-6.75 2.25L12 21l-2.25-6.75L3 12l6.75-2.25Z"], 0.06, 0.95, Look::Framed),
    (
        "a sparkle, a stock sign",
        &[
            "M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z",
            "M20 3v4",
            "M22 5h-4",
            "M4 17v2",
            "M5 18H3",
        ],
        0.06,
        0.95,
        Look::Whole,
    ),
    (
        "a brain, a stock sign",
        &[
            "M12 18V5",
            "M15 13a4.17 4.17 0 0 1-3-4 4.17 4.17 0 0 1-3 4",
            "M17.598 6.5A3 3 0 1 0 12 5a3 3 0 1 0-5.598 1.5",
            "M17.997 5.125a4 4 0 0 1 2.526 5.77",
            "M18 18a4 4 0 0 0 2-7.464",
            "M19.967 17.483A4 4 0 1 1 12 18a4 4 0 1 1-7.967-.517",
            "M6 18a4 4 0 0 1-2-7.464",
            "M6.003 5.125a4 4 0 0 0-2.526 5.77",
        ],
        0.06,
        0.9,
        Look::Whole,
    ),
    ("a code sign, a stock sign", &["m16 18 6-6-6-6", "m8 6-6 6 6 6"], 0.05, 0.95, Look::Framed),
    (
        "a code sign, a stock sign",
        &["M8 3H7a2 2 0 0 0-2 2v5a2 2 0 0 1-2 2 2 2 0 0 1 2 2v5c0 1.1.9 2 2 2h1", "M16 21h1a2 2 0 0 0 2-2v-5c0-1.1.9-2 2-2a2 2 0 0 1-2-2V5a2 2 0 0 0-2-2h-1"],
        0.05,
        0.95,
        Look::Framed,
    ),
    ("a code sign, a stock sign", &["m4 17 6-6-6-6", "M12 19h8"], 0.05, 0.95, Look::Framed),
];

/// The signs every reader refuses, made once.
pub(crate) fn sign_references() -> &'static [Reference] {
    static SIGN_REFERENCES: Lazy<Vec<Reference>> = Lazy::new(|| {
        SIGNS
            .iter()
            .map(|(name, paths, near, keep, look)| {
                let parts: Vec<Vec<P>> = paths
                    .iter()
                    .flat_map(|d| {
                        read_path(d)
                            .and_then(|path| flatten(&path))
                            .expect("the signs are valid paths")
                    })
                    .collect();
                Reference::new(name.to_string(), &parts, *near, None, *keep, *look)
            })
            .collect()
    });
    &SIGN_REFERENCES
}

/// One way the drawing could be read: an outline, and its grid when a reference is checked
/// against it.
struct View {
    shape: Vec<P>,
    grid: OnceCell<Grid>,
}

impl View {
    fn grid(&self) -> &Grid {
        self.grid.get_or_init(|| Grid::new(&self.shape))
    }
}

struct Group<'a> {
    parts: Vec<&'a Vec<P>>,
    length: f64,
    bx: [f64; 4],
    center: P,
}

impl Clone for Group<'_> {
    fn clone(&self) -> Self {
        Group {
            parts: self.parts.clone(),
            length: self.length,
            bx: self.bx,
            center: self.center,
        }
    }
}

/// Every group of parts that carries at least half of the lines, the whole first. At most six
/// groups: the smallest part joins the part nearest to it.
fn subsets(groups: &[Group<'_>]) -> Vec<Vec<P>> {
    let mut groups: Vec<Group<'_>> = groups.to_vec();
    while groups.len() > 6 {
        groups.sort_by(|a, b| {
            a.length
                .partial_cmp(&b.length)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let small = groups.remove(0);
        let far =
            |g: &Group<'_>| hypot2(g.center[0] - small.center[0], g.center[1] - small.center[1]);
        let mut near = 0;
        for i in 0..groups.len() {
            if far(&groups[i]) < far(&groups[near]) {
                near = i;
            }
        }
        let target = &mut groups[near];
        target.parts.extend(small.parts.iter().copied());
        target.length += small.length;
    }
    let mut total = 0.0;
    for g in &groups {
        total += g.length;
    }
    let all = (1u32 << groups.len()) - 1;
    let mut out = Vec::new();
    let mut pick = all;
    while pick > 0 {
        let chosen: Vec<&Group<'_>> = groups
            .iter()
            .enumerate()
            .filter(|(i, _)| pick & (1 << i) != 0)
            .map(|(_, g)| g)
            .collect();
        let mut carried = 0.0;
        for g in &chosen {
            carried += g.length;
        }
        if pick == all || carried >= total * 0.5 {
            let parts: Vec<&Vec<P>> = chosen
                .iter()
                .flat_map(|g| g.parts.iter().copied())
                .collect();
            out.push(outline(&parts));
        }
        pick -= 1;
    }
    out
}

/// The pictures a drawing could be read as: the whole, every group of its parts that carries at
/// least half of its lines (a lock with a flourish is still a lock), and, for signs that stay
/// themselves in a frame, the same again with the frame taken away (a lock drawn on a card is still
/// a lock).
fn views(marks: &[Drawn]) -> (Vec<View>, usize) {
    let all: Vec<Group<'_>> = marks
        .iter()
        .flat_map(|m| m.parts.iter())
        .map(|part| {
            let length = length_of(part);
            let mut bx = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
            for &[x, y] in part {
                bx = [bx[0].min(x), bx[1].min(y), bx[2].max(x), bx[3].max(y)];
            }
            Group {
                parts: vec![part],
                length,
                bx,
                center: [(bx[0] + bx[2]) / 2.0, (bx[1] + bx[3]) / 2.0],
            }
        })
        .collect();
    // A frame: a closed part whose box holds every other part.
    let closed = |g: &Group<'_>| {
        let part = g.parts[0];
        let (first, last) = (part[0], part[part.len() - 1]);
        hypot2(first[0] - last[0], first[1] - last[1]) < 0.01
    };
    let frames: Vec<usize> = (0..all.len())
        .filter(|&f| {
            let fb = all[f].bx;
            all.len() > 1
                && closed(&all[f])
                && all.iter().enumerate().all(|(g, other)| {
                    g == f
                        || (other.bx[0] >= fb[0] - 0.01
                            && other.bx[1] >= fb[1] - 0.01
                            && other.bx[2] <= fb[2] + 0.01
                            && other.bx[3] <= fb[3] + 0.01)
                })
        })
        .collect();
    let mut shapes = subsets(&all);
    let parts = shapes.len();
    for f in frames {
        let rest: Vec<Group<'_>> = all
            .iter()
            .enumerate()
            .filter(|(g, _)| *g != f)
            .map(|(_, g)| g.clone())
            .collect();
        shapes.extend(subsets(&rest));
    }
    let views = shapes
        .into_iter()
        .map(|shape| View {
            shape,
            grid: OnceCell::new(),
        })
        .collect();
    (views, parts)
}

/// The first reference the drawing reads as, or nothing.
pub(crate) fn lookalike<'r>(
    marks: &[Drawn],
    references: impl IntoIterator<Item = &'r Reference>,
    self_id: Option<&str>,
) -> Option<&'r Reference> {
    let (seen, parts) = views(marks);
    // The whole is the first view; "parts" is every group; "framed" adds the frame's groups.
    let range = |look: Look| match look {
        Look::Whole => 0..parts.min(1),
        Look::Parts => 0..parts,
        Look::Framed => 0..seen.len(),
    };
    for reference in references {
        if self_id.is_some() && reference.self_id.as_deref() == self_id {
            continue;
        }
        for view in &seen[range(reference.look)] {
            if view.shape.is_empty() || reference.shape.is_empty() {
                continue;
            }
            if close_to(&view.shape, &reference.grid, reference.near, reference.keep)
                && close_to(
                    &reference.shape,
                    view.grid(),
                    reference.near,
                    reference.whole,
                )
            {
                return Some(reference);
            }
        }
    }
    None
}

/// `Math.sin`, `Math.cos`, `Math.atan2` and `Math.cbrt` as Node computes them, bit for bit.
///
/// V8 carries its own ports of fdlibm (`src/base/ieee754.cc`), and the platform's functions differ
/// from them in the last bit often enough to matter: an arc's step count is `ceil(14 * sweep / pi)`,
/// and a semicircle's sweep is pi up to the last bit of `atan2` (17% of `atan2` answers differed on
/// macOS). Node on Apple Silicon is built with clang, which fuses `a + b * c` within an expression
/// into one rounding, so the ports fuse where clang does (`mul_add`, exact on every platform). Held
/// to Node 24 and 26 on Apple Silicon over 900,000 inputs in the ranges the reader uses, and by
/// `tests/fixtures/icons/math.json.gz` in the tests. An x86_64 build of Node does not fuse and can
/// differ from both in the last bit. `pow` and `sqrt` are not here: V8's and Rust's agree.
pub(crate) mod js {
    fn fma(a: f64, b: f64, c: f64) -> f64 {
        a.mul_add(b, c)
    }
    fn hi(x: f64) -> i32 {
        (x.to_bits() >> 32) as i32
    }
    fn lo(x: f64) -> u32 {
        x.to_bits() as u32
    }
    fn words(hi: u32, lo: u32) -> f64 {
        f64::from_bits(((hi as u64) << 32) | lo as u64)
    }
    fn hex(hi: u32, lo: u32) -> f64 {
        words(hi, lo)
    }

    /// `Math.atan`.
    fn atan(x0: f64) -> f64 {
        let atanhi = [
            hex(0x3FDDAC67, 0x0561BB4F),
            hex(0x3FE921FB, 0x54442D18),
            hex(0x3FEF730B, 0xD281F69B),
            hex(0x3FF921FB, 0x54442D18),
        ];
        let atanlo = [
            hex(0x3C7A2B7F, 0x222F65E2),
            hex(0x3C81A626, 0x33145C07),
            hex(0x3C700788, 0x7AF0CBBD),
            hex(0x3C91A626, 0x33145C07),
        ];
        let at = [
            hex(0x3FD55555, 0x5555550D),
            hex(0xBFC99999, 0x9998EBC4),
            hex(0x3FC24924, 0x920083FF),
            hex(0xBFBC71C6, 0xFE231671),
            hex(0x3FB745CD, 0xC54C206E),
            hex(0xBFB3B0F2, 0xAF749A6D),
            hex(0x3FB10D66, 0xA0D03D51),
            hex(0xBFADDE2D, 0x52DEFD9A),
            hex(0x3FA97B4B, 0x24760DEB),
            hex(0xBFA2B444, 0x2C6A6C2F),
            hex(0x3F90AD3A, 0xE322DA11),
        ];
        let mut x = x0;
        let hx = hi(x);
        let ix = hx & 0x7fffffff;
        let id: i32;
        if ix >= 0x44100000 {
            if ix > 0x7ff00000 || (ix == 0x7ff00000 && lo(x) != 0) {
                return x + x;
            }
            return if hx > 0 {
                atanhi[3] + atanlo[3]
            } else {
                -atanhi[3] - atanlo[3]
            };
        }
        if ix < 0x3fdc0000 {
            if ix < 0x3e400000 {
                return x;
            }
            id = -1;
        } else {
            x = x.abs();
            if ix < 0x3ff30000 {
                if ix < 0x3fe60000 {
                    id = 0;
                    x = fma(2.0, x, -1.0) / (2.0 + x);
                } else {
                    id = 1;
                    x = (x - 1.0) / (x + 1.0);
                }
            } else if ix < 0x40038000 {
                id = 2;
                x = (x - 1.5) / fma(1.5, x, 1.0);
            } else {
                id = 3;
                x = -1.0 / x;
            }
        }
        let z = x * x;
        let w = z * z;
        let s1 = z * fma(
            w,
            fma(
                w,
                fma(w, fma(w, fma(w, at[10], at[8]), at[6]), at[4]),
                at[2],
            ),
            at[0],
        );
        let s2 = w * fma(w, fma(w, fma(w, fma(w, at[9], at[7]), at[5]), at[3]), at[1]);
        if id < 0 {
            return fma(-x, s1 + s2, x);
        }
        let i = id as usize;
        let z = atanhi[i] - (fma(x, s1 + s2, -atanlo[i]) - x);
        if hx < 0 {
            -z
        } else {
            z
        }
    }

    /// `Math.atan2`.
    pub fn atan2(y: f64, x: f64) -> f64 {
        let pi_o_4 = hex(0x3FE921FB, 0x54442D18);
        let pi_o_2 = hex(0x3FF921FB, 0x54442D18);
        let pi = hex(0x400921FB, 0x54442D18);
        let pi_lo = hex(0x3CA1A626, 0x33145C07);
        let (hx, lx) = (hi(x), lo(x));
        let ix = hx & 0x7fffffff;
        let (hy, ly) = (hi(y), lo(y));
        let iy = hy & 0x7fffffff;
        if x.is_nan() || y.is_nan() {
            return x + y;
        }
        if hx == 0x3ff00000 && lx == 0 {
            return atan(y);
        }
        let mut m = ((hy >> 31) & 1) | ((hx >> 30) & 2);
        if (iy as u32 | ly) == 0 {
            return match m {
                0 | 1 => y,
                2 => pi,
                _ => -pi,
            };
        }
        if (ix as u32 | lx) == 0 {
            return if hy < 0 { -pi_o_2 } else { pi_o_2 };
        }
        if ix == 0x7ff00000 {
            if iy == 0x7ff00000 {
                return match m {
                    0 => pi_o_4,
                    1 => -pi_o_4,
                    2 => 3.0 * pi_o_4,
                    _ => -3.0 * pi_o_4,
                };
            }
            return match m {
                0 => 0.0,
                1 => -0.0,
                2 => pi,
                _ => -pi,
            };
        }
        if iy == 0x7ff00000 {
            return if hy < 0 { -pi_o_2 } else { pi_o_2 };
        }
        let k = (iy - ix) >> 20;
        let z = if k > 60 {
            m &= 1;
            pi_o_2 + 0.5 * pi_lo
        } else if hx < 0 && k < -60 {
            0.0
        } else {
            atan((y / x).abs())
        };
        match m {
            0 => z,
            1 => -z,
            2 => pi - (z - pi_lo),
            _ => (z - pi_lo) - pi,
        }
    }

    /// `Math.cbrt`.
    pub fn cbrt(x: f64) -> f64 {
        const B1: u32 = 715094163;
        const B2: u32 = 696219795;
        let p0 = hex(0x3ffe03e6, 0x0f61e692);
        let p1 = hex(0xbffe28e0, 0x92f02420);
        let p2 = hex(0x3ff9f160, 0x4a49d6c2);
        let p3 = hex(0xbfe844cb, 0xbee751d9);
        let p4 = hex(0x3fc2b000, 0xd4e4edd7);
        let mut hx = hi(x) as u32;
        let low = lo(x);
        let sign = hx & 0x80000000;
        hx ^= sign;
        if hx >= 0x7ff00000 {
            return x + x;
        }
        let mut t;
        if hx < 0x00100000 {
            if (hx | low) == 0 {
                return x;
            }
            t = words(0x43500000, 0);
            t *= x;
            let high = hi(t) as u32;
            t = words(sign | ((high & 0x7fffffff) / 3 + B2), 0);
        } else {
            t = words(sign | (hx / 3 + B1), 0);
        }
        let r = (t * t) * (t / x);
        t *= (p0 + r * (p1 + r * p2)) + ((r * r) * r) * (p3 + r * p4);
        t = f64::from_bits((t.to_bits().wrapping_add(0x80000000)) & 0xffffffffc0000000);
        let s = t * t;
        let mut r = x / s;
        let w = t + t;
        r = (r - t) / (w + r);
        t + t * r
    }

    fn kernel_sin(x: f64, y: f64, iy: i32) -> f64 {
        let s1 = hex(0xBFC55555, 0x55555549);
        let s2 = hex(0x3F811111, 0x1110F8A6);
        let s3 = hex(0xBF2A01A0, 0x19C161D5);
        let s4 = hex(0x3EC71DE3, 0x57B1FE7D);
        let s5 = hex(0xBE5AE5E6, 0x8A2B9CEB);
        let s6 = hex(0x3DE5D93A, 0x5ACFD57C);
        let ix = hi(x) & 0x7fffffff;
        if ix < 0x3e400000 && (x as i32) == 0 {
            return x;
        }
        let z = x * x;
        let v = z * x;
        let r = fma(z, fma(z, fma(z, fma(z, s6, s5), s4), s3), s2);
        if iy == 0 {
            fma(v, fma(z, r, s1), x)
        } else {
            x - fma(-v, s1, fma(z, 0.5 * y - v * r, -y))
        }
    }

    fn kernel_cos(x: f64, y: f64) -> f64 {
        let c1 = hex(0x3FA55555, 0x5555554C);
        let c2 = hex(0xBF56C16C, 0x16C15177);
        let c3 = hex(0x3EFA01A0, 0x19CB1590);
        let c4 = hex(0xBE927E4F, 0x809C52AD);
        let c5 = hex(0x3E21EE9E, 0xBDB4B1C4);
        let c6 = hex(0xBDA8FAE9, 0xBE8838D4);
        let ix = hi(x) & 0x7fffffff;
        if ix < 0x3e400000 && (x as i32) == 0 {
            return 1.0;
        }
        let z = x * x;
        let r = z * fma(z, fma(z, fma(z, fma(z, fma(z, c6, c5), c4), c3), c2), c1);
        let zr_xy = fma(z, r, -(x * y));
        if ix < 0x3FD33333 {
            return 1.0 - fma(0.5, z, -zr_xy);
        }
        let qx = if ix > 0x3fe90000 {
            0.28125
        } else {
            words((ix - 0x00200000) as u32, 0)
        };
        let hz = fma(0.5, z, -qx);
        let a = 1.0 - qx;
        a - (hz - zr_xy)
    }

    const NPIO2_HW: [i32; 32] = [
        0x3FF921FB, 0x400921FB, 0x4012D97C, 0x401921FB, 0x401F6A7A, 0x4022D97C, 0x4025FDBB,
        0x402921FB, 0x402C463A, 0x402F6A7A, 0x4031475C, 0x4032D97C, 0x40346B9C, 0x4035FDBB,
        0x40378FDB, 0x403921FB, 0x403AB41B, 0x403C463A, 0x403DD85A, 0x403F6A7A, 0x40407E4C,
        0x4041475C, 0x4042106C, 0x4042D97C, 0x4043A28C, 0x40446B9C, 0x404534AC, 0x4045FDBB,
        0x4046C6CB, 0x40478FDB, 0x404858EB, 0x404921FB,
    ];

    /// `x` less a whole number of quarter turns, as two doubles, and that number; `None` past the
    /// medium range, where the caller has no use for the answer.
    fn rem_pio2(x: f64) -> Option<(i32, f64, f64)> {
        let invpio2 = hex(0x3FE45F30, 0x6DC9C883);
        let pio2_1 = hex(0x3FF921FB, 0x54400000);
        let pio2_1t = hex(0x3DD0B461, 0x1A626331);
        let pio2_2 = hex(0x3DD0B461, 0x1A600000);
        let pio2_2t = hex(0x3BA3198A, 0x2E037073);
        let pio2_3 = hex(0x3BA3198A, 0x2E000000);
        let pio2_3t = hex(0x397B839A, 0x252049C1);
        let hx = hi(x);
        let ix = hx & 0x7fffffff;
        if ix <= 0x3fe921fb {
            return Some((0, x, 0.0));
        }
        if ix < 0x4002d97c {
            return Some(if hx > 0 {
                let mut z = x - pio2_1;
                if ix != 0x3ff921fb {
                    let y0 = z - pio2_1t;
                    (1, y0, (z - y0) - pio2_1t)
                } else {
                    z -= pio2_2;
                    let y0 = z - pio2_2t;
                    (1, y0, (z - y0) - pio2_2t)
                }
            } else {
                let mut z = x + pio2_1;
                if ix != 0x3ff921fb {
                    let y0 = z + pio2_1t;
                    (-1, y0, (z - y0) + pio2_1t)
                } else {
                    z += pio2_2;
                    let y0 = z + pio2_2t;
                    (-1, y0, (z - y0) + pio2_2t)
                }
            });
        }
        if ix > 0x413921fb {
            return None;
        }
        let t = x.abs();
        let n = fma(t, invpio2, 0.5) as i32;
        let fn_ = n as f64;
        let mut r = fma(-fn_, pio2_1, t);
        let mut w = fn_ * pio2_1t;
        let mut y0;
        if n < 32 && ix != NPIO2_HW[(n - 1) as usize] {
            y0 = r - w;
        } else {
            let j = ix >> 20;
            y0 = r - w;
            let mut i = j - ((hi(y0) >> 20) & 0x7ff);
            if i > 16 {
                let t = r;
                w = fn_ * pio2_2;
                r = t - w;
                w = fma(fn_, pio2_2t, -((t - r) - w));
                y0 = r - w;
                i = j - ((hi(y0) >> 20) & 0x7ff);
                if i > 49 {
                    let t = r;
                    w = fn_ * pio2_3;
                    r = t - w;
                    w = fma(fn_, pio2_3t, -((t - r) - w));
                    y0 = r - w;
                }
            }
        }
        let y1 = (r - y0) - w;
        Some(if hx < 0 { (-n, -y0, -y1) } else { (n, y0, y1) })
    }

    /// `Math.sin`.
    pub fn sin(x: f64) -> f64 {
        let ix = hi(x) & 0x7fffffff;
        if ix <= 0x3fe921fb {
            return kernel_sin(x, 0.0, 0);
        }
        if ix >= 0x7ff00000 {
            return f64::NAN;
        }
        let Some((n, y0, y1)) = rem_pio2(x) else {
            return x.sin();
        };
        match n & 3 {
            0 => kernel_sin(y0, y1, 1),
            1 => kernel_cos(y0, y1),
            2 => -kernel_sin(y0, y1, 1),
            _ => -kernel_cos(y0, y1),
        }
    }

    /// `Math.cos`.
    pub fn cos(x: f64) -> f64 {
        let ix = hi(x) & 0x7fffffff;
        if ix <= 0x3fe921fb {
            return kernel_cos(x, 0.0);
        }
        if ix >= 0x7ff00000 {
            return f64::NAN;
        }
        let Some((n, y0, y1)) = rem_pio2(x) else {
            return x.cos();
        };
        match n & 3 {
            0 => kernel_cos(y0, y1),
            1 => -kernel_sin(y0, y1, 1),
            2 => -kernel_cos(y0, y1),
            _ => kernel_sin(y0, y1, 1),
        }
    }
}
