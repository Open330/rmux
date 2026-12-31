use super::OverlayFrame;

type PopupRow<'a> = (&'a [u8], &'a [u8]);

struct PopupFrame<'a> {
    rows: Vec<PopupRow<'a>>,
    cursor: &'a [u8],
}

/// Diff only self-contained, ordered popup rows, against the last frame that
/// was actually emitted. Never cache a delta: switches and refresh-client must
/// still be able to restore the entire popup, including its cursor state.
pub(in crate::pane_io) fn popup_frame_delta(
    cache: Option<&[u8]>,
    visible: bool,
    overlay: &OverlayFrame,
) -> Option<Vec<u8>> {
    if !overlay.row_diff || !overlay.persistent || !visible {
        return None;
    }
    let before = parse_popup_frame(cache?)?;
    let after = parse_popup_frame(&overlay.frame)?;
    if before.rows.len() != after.rows.len()
        || before.rows.iter().zip(&after.rows).any(|(a, b)| a.0 != b.0)
    {
        return None;
    }
    let mut delta = Vec::new();
    for (previous, next) in before.rows.iter().zip(&after.rows) {
        if previous.1 == next.1 {
            continue;
        }
        match record_span_delta(previous.1, next.1) {
            Some(spans) => delta.extend_from_slice(&spans),
            None => delta.extend_from_slice(next.1),
        }
    }
    // PopupOverlayState appends the cursor after all rows. It is independent
    // of their contents: a cursor-only update must also reach the terminal.
    if !delta.is_empty() || before.cursor != after.cursor {
        delta.extend_from_slice(after.cursor);
    }
    Some(delta)
}

/// Self-contained popup records: each saves the cursor (`ESC 7` or `CSI s`),
/// resets SGR, positions, draws, resets SGR and restores the cursor. Content
/// rows and border edges use the two save forms.
///
/// Records may only be diffed independently when none overdraws another, so
/// records sharing a row must have measurable, disjoint column spans.
/// Anything else (nested menus, transient messages, unknown layouts) falls
/// back to a full frame.
fn parse_popup_frame(frame: &[u8]) -> Option<PopupFrame<'_>> {
    let mut rest = frame;
    let mut rows = Vec::new();
    let mut spans: Vec<(u16, u16, Option<usize>)> = Vec::new();
    while rest.starts_with(b"\x1b7") || rest.starts_with(b"\x1b[s") {
        let (position, end_marker) = if let Some(position) = rest.strip_prefix(b"\x1b7\x1b[0m\x1b[")
        {
            (position, &b"\x1b[0m\x1b8"[..])
        } else {
            (
                rest.strip_prefix(b"\x1b[s\x1b[0m\x1b[")?,
                &b"\x1b[0m\x1b[u"[..],
            )
        };
        let h = position.iter().position(|byte| *byte == b'H')?;
        let coordinates = std::str::from_utf8(&position[..h]).ok()?;
        let (y, x) = coordinates.split_once(';')?;
        let y: u16 = y.parse().ok()?;
        let x: u16 = x.parse().ok()?;
        let header = rest.len() - position.len() + h + 1;
        let end = rest[header..]
            .windows(end_marker.len())
            .position(|window| window == end_marker)?
            + header
            + end_marker.len();
        let row = &rest[..end];
        let body = &rest[header..end - end_marker.len()];
        spans.push((y, x, crate::renderer::styled_row_width(body)));
        rows.push((&rest[..header], row));
        rest = &rest[end..];
    }
    if rows.is_empty() || !records_are_disjoint(&mut spans) || !is_popup_cursor(rest) {
        return None;
    }
    Some(PopupFrame { rows, cursor: rest })
}

fn records_are_disjoint(spans: &mut [(u16, u16, Option<usize>)]) -> bool {
    spans.sort_by_key(|(y, x, _)| (*y, *x));
    spans.windows(2).all(|pair| {
        let ((y1, x1, width), (y2, x2, _)) = (pair[0], pair[1]);
        y1 != y2 || width.is_some_and(|width| usize::from(x1) + width <= usize::from(x2))
    })
}

/// Repaint only the changed columns of one styled popup record, keeping the
/// record's cursor save/restore and SGR reset around the spans.
fn record_span_delta(previous: &[u8], next: &[u8]) -> Option<Vec<u8>> {
    let (open, close): (&[u8], &[u8]) = if next.starts_with(b"\x1b7") {
        (b"\x1b7", b"\x1b[0m\x1b8")
    } else {
        (b"\x1b[s", b"\x1b[0m\x1b[u")
    };
    let body = |record: &'_ [u8]| -> Option<(u16, u16, std::ops::Range<usize>)> {
        let after_reset = record.strip_prefix(open)?.strip_prefix(b"\x1b[0m\x1b[")?;
        let h = after_reset.iter().position(|byte| *byte == b'H')?;
        let (y, x) = std::str::from_utf8(&after_reset[..h])
            .ok()?
            .split_once(';')?;
        let start = record.len() - after_reset.len() + h + 1;
        let end = record.len().checked_sub(close.len())?;
        record.ends_with(close).then_some(())?;
        Some((y.parse().ok()?, x.parse().ok()?, start..end))
    };
    let (y, x, before) = body(previous)?;
    let (_, _, after) = body(next)?;
    let spans = crate::renderer::styled_row_span_delta(
        &previous[before],
        &next[after],
        y.checked_sub(1)?,
        x.checked_sub(1)?,
    )?;
    let mut delta = Vec::with_capacity(open.len() + spans.len() + close.len());
    delta.extend_from_slice(open);
    delta.extend_from_slice(&spans);
    delta.extend_from_slice(close);
    (delta.len() < next.len()).then_some(delta)
}

/// Accept only render_popup_cursor's output, or a row-only renderer frame.
/// Unknown trailing commands must retain the conservative full-frame path.
fn is_popup_cursor(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes == b"\x1b[?25l" {
        return true;
    }
    let Some(position) = bytes.strip_prefix(b"\x1b[") else {
        return false;
    };
    let Some(h) = position.iter().position(|byte| *byte == b'H') else {
        return false;
    };
    let Ok(coordinates) = std::str::from_utf8(&position[..h]) else {
        return false;
    };
    let Some((y, x)) = coordinates.split_once(';') else {
        return false;
    };
    let valid_coordinate = |value: &str| {
        value.as_bytes().iter().all(u8::is_ascii_digit) && value.parse::<u16>().is_ok_and(|n| n > 0)
    };
    valid_coordinate(y)
        && valid_coordinate(x)
        && matches!(&position[h + 1..], b"\x1b[?25h" | b"\x1b[?25l")
}

#[cfg(test)]
pub(super) fn popup_rows(frame: &[u8]) -> Option<Vec<PopupRow<'_>>> {
    Some(parse_popup_frame(frame)?.rows)
}
