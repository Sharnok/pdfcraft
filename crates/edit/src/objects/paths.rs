//! Standalone painted paths (ISO 32000-2 §§8.4–8.5). Only contiguous construction
//! and paint operators belong to an item. A clip, marked semantic content, or an
//! unresolved graphics state makes the affected paths ineligible.
use std::{collections::BTreeSet, ops::Range, sync::Arc};

use kurbo::{BezPath, Line, ParamCurve, ParamCurveNearest, PathEl, Point, Rect, Shape};
use pdfcraft_content::{Matrix, Op, Pieces};
use pdfcraft_cos::{Document, Object};

use super::{EditableObject, ObjectKind, ObjectTarget, checked_streams, valid_rect};
use crate::{EditError, text::ContentStream};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Geometry {
    path: BezPath,
    fill: bool,
    even_odd: bool,
    stroke_radius: Option<f64>,
}

impl Geometry {
    pub(super) fn intersects(&self, area: Rect) -> bool {
        let radius = self.stroke_radius.unwrap_or_default();
        let area = area.inflate(radius, radius);
        let corners = [Point::new(area.x0, area.y0), Point::new(area.x1, area.y0), Point::new(area.x1, area.y1), Point::new(area.x0, area.y1)];
        if self.fill && corners.iter().any(|p| self.hit(*p, 0.0)) {
            return true;
        }
        self.path.segments().any(|s| {
            area.contains(s.start())
                || area.contains(s.end())
                || (0..4).any(|i| !s.intersect_line(Line::new(corners[i], corners[(i + 1) % 4])).is_empty())
        })
    }

    pub(super) fn hit(&self, point: Point, tolerance: f64) -> bool {
        if self.fill {
            let winding = self.path.winding(point);
            if (self.even_odd && winding % 2 != 0) || (!self.even_odd && winding != 0) {
                return true;
            }
        }
        let reach = tolerance + self.stroke_radius.unwrap_or_default();
        self.path.segments().any(|s| s.nearest(point, 0.1).distance_sq <= reach * reach)
    }
}

pub(super) struct Found {
    pub object: EditableObject,
    pub paint: usize,
    span: Range<usize>,
    ctm: Matrix,
    paste_clip: Option<Rect>,
}

#[derive(Clone, Copy)]
struct State {
    ctm: Matrix,
    width: f64,
    restricted: bool,
    paste_clip: Option<Rect>,
}

fn painted_object(mut path: BezPath, paint: &[u8], state: State, index: usize) -> Option<EditableObject> {
    let fill = !matches!(paint, b"S" | b"s");
    if fill {
        // PDF fills implicitly close every open subpath, including holes. Keep the original
        // instructions in the document; only the picking geometry needs those closing edges.
        let mut closed = BezPath::new();
        let mut open = false;
        for &element in path.elements() {
            if matches!(element, PathEl::MoveTo(_)) && open {
                closed.close_path();
            }
            closed.push(element);
            open = !matches!(element, PathEl::ClosePath);
        }
        if open {
            closed.close_path();
        }
        path = closed;
    } else if paint == b"s" {
        path.close_path();
    }
    let [a, b, c, d, _, _] = state.ctm.0;
    let stroke = !matches!(paint, b"f" | b"F" | b"f*");
    // Maximum stretch of the CTM (largest singular value), including shear.
    let radius = stroke.then(|| 0.25 * state.width * ((a + d).hypot(b - c) + (a - d).hypot(b + c)));
    let pad = radius.unwrap_or_default().max(0.25);
    let bounds = path.bounding_box().inflate(pad, pad);
    let rect = [bounds.x0, bounds.y0, bounds.x1, bounds.y1];
    if !valid_rect(rect) || state.paste_clip.is_some_and(|clip| !clip.contains_rect(bounds)) {
        return None;
    }
    let geom = Geometry { path, fill, even_odd: paint.ends_with(b"*"), stroke_radius: radius };
    Some(EditableObject {
        target: ObjectTarget { kind: ObjectKind::Path, index },
        rect,
        content_type: "path",
        text: None,
        path: Some(Arc::new(geom)),
    })
}

fn construct(path: &mut BezPath, op: &Op, matrix: Matrix) -> Option<()> {
    let point = |x, y| Point::from(matrix.apply(x, y));
    match op.op.as_slice() {
        b"m" => {
            let [x, y] = op.nums()?;
            path.move_to(point(x, y));
        }
        b"re" => {
            let [x, y, w, h] = op.nums()?;
            path.move_to(point(x, y));
            for p in [point(x + w, y), point(x + w, y + h), point(x, y + h)] {
                path.line_to(p);
            }
            path.close_path();
        }
        _ if path.elements().is_empty() => return None,
        b"l" => {
            let [x, y] = op.nums()?;
            path.line_to(point(x, y));
        }
        b"c" => {
            let [a, b, c, d, x, y] = op.nums()?;
            path.curve_to(point(a, b), point(c, d), point(x, y));
        }
        b"v" => {
            let [c, d, x, y] = op.nums()?;
            path.curve_to(path.current_position()?, point(c, d), point(x, y));
        }
        b"y" => {
            let [a, b, x, y] = op.nums()?;
            path.curve_to(point(a, b), point(x, y), point(x, y));
        }
        b"h" if op.operands.is_empty() => path.close_path(),
        _ => return None,
    }
    Some(())
}

pub(super) fn scan(doc: &Document, streams: &[ContentStream], pieces: &Pieces) -> Vec<Found> {
    let parsed = pieces.parse();
    if parsed.skipped != 0 || parsed.ambiguous_images != 0 || parsed.ops.len() > 100_000 {
        return Vec::new();
    }
    // PdfCraft-owned streams already have dedicated editing commands. Keep their metadata and paint together.
    let mut owned = Vec::with_capacity(streams.len());
    let mut pasted = Vec::with_capacity(streams.len());
    for s in streams {
        let stream = doc.resolve(&s.entry);
        let dict = stream.as_dict();
        let paste = dict.and_then(|d| d.get(b"PCMark")).and_then(Object::as_name) == Some(b"Pasted");
        pasted.push(paste);
        owned.push(!paste && dict.is_some_and(|d| d.iter().any(|(k, _)| k.starts_with(b"PC"))));
    }
    let mut state = State { ctm: Matrix::IDENTITY, width: 1.0, restricted: false, paste_clip: None };
    let mut stack = Vec::new();
    let mut marked = Vec::new();
    let mut in_text = false;
    let mut start = None;
    let mut eligible = true;
    let mut path = BezPath::new();
    let mut out = Vec::new();
    for (i, op) in parsed.ops.iter().enumerate() {
        let name = op.op.as_slice();
        match name {
            b"m" | b"l" | b"re" | b"c" | b"v" | b"y" | b"h" => {
                start.get_or_insert(op.span.start);
                let (a, b) = pieces.pieces_of(op);
                eligible &= !in_text
                    && !state.restricted
                    && !marked.last().copied().unwrap_or(false)
                    && !owned[a..=b].contains(&true)
                    && path.elements().len() < 8192;
                if eligible {
                    eligible = construct(&mut path, op, state.ctm).is_some();
                }
                continue;
            }
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                let (a, b) = pieces.pieces_of(op);
                if let Some(first) = start.take()
                    && eligible
                    && !op.is("n")
                    && !owned[a..=b].contains(&true)
                    && op.operands.is_empty()
                    && !path.is_empty()
                    && path.is_finite()
                    && state.ctm.invert().is_some()
                    && let Some(object) = painted_object(std::mem::take(&mut path), name, state, out.len())
                {
                    out.push(Found { object, paint: i, span: first..op.span.end, ctm: state.ctm, paste_clip: state.paste_clip });
                    if out.len() > 5000 {
                        return Vec::new();
                    }
                }
                path = BezPath::new();
                eligible = true;
                continue;
            }
            b"q" => {
                if stack.len() >= 1024 {
                    return Vec::new();
                }
                stack.push(state);
            }
            b"Q" => {
                let Some(saved) = stack.pop() else { return Vec::new() };
                state = saved;
            }
            b"cm" => match op.nums::<6>() {
                Some(m) => state.ctm = Matrix(m).then(&state.ctm),
                None => state.restricted = true,
            },
            b"w" => match op.nums::<1>() {
                Some([w]) if w.is_finite() && w >= 0.0 => state.width = w,
                _ => state.restricted = true,
            },
            b"W" | b"W*" => {
                // Ungrouping the clipboard's synthetic Form inserts a rectangular BBox clip.
                // A single axis-aligned rectangle can be proven to enclose the entire item.
                // Verify the geometry even on streams that claim to come from the clipboard.
                let (a, b) = pieces.pieces_of(op);
                let [xx, xy, yx, yy, _, _] = state.ctm.0;
                let rectangle = i.checked_sub(1).and_then(|j| parsed.ops.get(j)).is_some_and(|prev| prev.is("re") && start == Some(prev.span.start));
                if pasted[a] && a == b && eligible && rectangle && ((xy == 0.0 && yx == 0.0) || (xx == 0.0 && yy == 0.0)) && path.is_finite() {
                    let bounds = path.bounding_box();
                    state.paste_clip = Some(state.paste_clip.map_or(bounds, |old| old.intersect(bounds)));
                } else {
                    state.restricted = true;
                }
            }
            b"gs" | b"scn" | b"SCN" => state.restricted = true,
            b"Tr" if op.num_back(0).is_none_or(|m| m >= 4.0) => state.restricted = true,
            b"BT" => in_text = true,
            b"ET" => in_text = false,
            b"BMC" | b"BDC" => {
                if marked.len() >= 1024 {
                    return Vec::new();
                }
                let skip = marked.last().copied().unwrap_or(false) || !op.is("BMC") || op.name_back(0) != Some(b"Artifact");
                marked.push(skip);
            }
            b"EMC" if marked.pop().is_none() => return Vec::new(),
            _ => {}
        }
        // A state change or any other operator interleaved in a path must survive independently.
        if start.is_some() {
            eligible = false;
        }
    }
    if stack.is_empty() && marked.is_empty() && !in_text { out } else { Vec::new() }
}

pub(super) fn rewrite(doc: &mut Document, page: usize, indexes: &[usize], offset: Option<[f64; 2]>) -> Result<(), EditError> {
    if indexes.is_empty() {
        return Ok(());
    }
    let streams = checked_streams(doc, page)?;
    let pieces = crate::text::joined(&streams);
    let paths = scan(doc, &streams, &pieces);
    let mut edits = Vec::new();
    for index in indexes.iter().copied().collect::<BTreeSet<_>>() {
        let item = paths.get(index).ok_or_else(|| EditError::Invalid("A selected path no longer exists.".into()))?;
        let replacement = if let Some([dx, dy]) = offset {
            let [x0, y0, x1, y1] = item.object.rect;
            if item.paste_clip.is_some_and(|c| !c.contains_rect(Rect::new(x0 + dx, y0 + dy, x1 + dx, y1 + dy))) {
                return Err(EditError::Invalid("The moved path would extend beyond its clip.".into()));
            }
            let inverse = item.ctm.invert().ok_or_else(|| EditError::Invalid("The path transform cannot be inverted.".into()))?;
            let [a, b, c, d, _, _] = inverse.0;
            let translation = [a * dx + c * dy, b * dx + d * dy];
            if !translation.iter().all(|v| v.is_finite() && v.abs() <= super::MAX_COORDINATE) {
                return Err(EditError::Invalid("The path move is too large.".into()));
            }
            let mut bytes = b" q ".to_vec();
            bytes.extend(pdfcraft_content::serialize_ops(&[Op::new(
                "cm",
                Matrix::translate(translation[0], translation[1]).0.map(Object::Real).to_vec(),
            )]));
            bytes.extend_from_slice(&pieces.data()[item.span.clone()]);
            bytes.extend_from_slice(b" Q ");
            bytes
        } else {
            vec![b' ']
        };
        edits.push((item.span.clone(), replacement));
    }
    let page = pdfcraft_model::page_at(doc, page).ok_or(EditError::NoSuchPage(page))?;
    let contents = crate::text::rewritten_contents(doc, &streams, pieces.splice(edits))?;
    doc.update_dict(page.obj, |d| d.set(b"Contents".to_vec(), contents))?;
    Ok(())
}
