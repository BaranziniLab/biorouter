use serde::{Deserialize, Deserializer};
use serde_json::Value;

pub(super) const PAGE_FORMAT: &str = "rows.v1";

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum TransferPageError {
    #[error("Invalid transfer page shape")]
    Shape,
    #[error("Unsupported transfer page format")]
    Format,
    #[error("Invalid transfer page columns")]
    Columns,
    #[error("Invalid transfer page row width")]
    RowWidth,
    #[error("Invalid transfer page snapshot")]
    Snapshot,
    #[error("Invalid transfer page termination")]
    Termination,
    #[error("Transfer page exceeds its row budget")]
    RowLimit,
    #[error("Transfer page exceeds its byte budget")]
    ByteLimit,
}

pub(super) struct Page {
    pub(super) bytes: Vec<u8>,
    pub(super) next_cursor: Option<String>,
    pub(super) row_count: usize,
    pub(super) snapshot: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePage {
    format: String,
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    snapshot: String,
    #[serde(deserialize_with = "deserialize_cursor")]
    next_cursor: Option<String>,
    completed: bool,
}

fn deserialize_cursor<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::deserialize(deserializer)
}

/// Pass the current request cursor and the remaining row and byte budgets,
/// capped at the per-page limits. The caller tracks cursors across pages and
/// validates the final total against the declared row count before publishing.
pub(super) fn decode_page(
    value: Value,
    expected_schema: &[String],
    snapshot: Option<&str>,
    request_cursor: Option<&str>,
    max_rows: usize,
    max_bytes: usize,
) -> Result<Page, TransferPageError> {
    let wire: WirePage = serde_json::from_value(value).map_err(|_| TransferPageError::Shape)?;
    if wire.format != PAGE_FORMAT {
        return Err(TransferPageError::Format);
    }
    if wire.columns != expected_schema
        || expected_schema.is_empty()
        || expected_schema.iter().any(String::is_empty)
        || expected_schema
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != expected_schema.len()
    {
        return Err(TransferPageError::Columns);
    }
    if wire.snapshot.is_empty() || snapshot.is_some_and(|expected| expected != wire.snapshot) {
        return Err(TransferPageError::Snapshot);
    }
    let next_cursor = wire.next_cursor;
    match next_cursor.as_deref() {
        None if wire.completed => {}
        Some(next) if !wire.completed && !next.is_empty() && Some(next) != request_cursor => {}
        _ => return Err(TransferPageError::Termination),
    }

    let row_count = wire.rows.len();
    if row_count > max_rows {
        return Err(TransferPageError::RowLimit);
    }
    let mut bytes = Vec::new();
    for row in &wire.rows {
        if row.len() != expected_schema.len() {
            return Err(TransferPageError::RowWidth);
        }
        append_record(&mut bytes, row, max_bytes)?;
    }
    Ok(Page {
        bytes,
        next_cursor,
        row_count,
        snapshot: wire.snapshot,
    })
}

pub(super) fn encode_header(
    columns: &[String],
    max_bytes: usize,
) -> Result<Vec<u8>, TransferPageError> {
    let mut bytes = Vec::new();
    append_record(&mut bytes, columns, max_bytes)?;
    Ok(bytes)
}

fn append_record(
    output: &mut Vec<u8>,
    fields: &[String],
    max_bytes: usize,
) -> Result<(), TransferPageError> {
    for (index, field) in fields.iter().enumerate() {
        if index != 0 {
            append(output, b",", max_bytes)?;
        }
        let bytes = field.as_bytes();
        if bytes.is_empty()
            || bytes
                .iter()
                .any(|byte| matches!(byte, b',' | b'"' | b'\r' | b'\n'))
        {
            append(output, b"\"", max_bytes)?;
            let mut chunks = bytes.split(|&byte| byte == b'"');
            if let Some(first) = chunks.next() {
                append(output, first, max_bytes)?;
            }
            for chunk in chunks {
                append(output, b"\"\"", max_bytes)?;
                append(output, chunk, max_bytes)?;
            }
            append(output, b"\"", max_bytes)?;
        } else {
            append(output, bytes, max_bytes)?;
        }
    }
    append(output, b"\r\n", max_bytes)
}

fn append(output: &mut Vec<u8>, bytes: &[u8], max_bytes: usize) -> Result<(), TransferPageError> {
    if bytes.len() > max_bytes.saturating_sub(output.len()) {
        return Err(TransferPageError::ByteLimit);
    }
    output.extend_from_slice(bytes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(rows: Value, cursor: Option<&str>, completed: bool) -> Value {
        json!({
            "format": PAGE_FORMAT,
            "columns": ["label", "note"],
            "rows": rows,
            "snapshot": "fixture-snapshot",
            "next_cursor": cursor,
            "completed": completed,
        })
    }

    fn schema() -> [String; 2] {
        ["label".into(), "note".into()]
    }

    fn decode(value: Value) -> Result<Page, TransferPageError> {
        decode_page(value, &schema(), None, None, 10, 1024)
    }

    #[test]
    fn rejects_invalid_wire_schema_with_static_errors() {
        for (field, value, expected) in [
            ("format", json!("rows.v2"), TransferPageError::Format),
            (
                "columns",
                json!(["note", "label"]),
                TransferPageError::Columns,
            ),
            (
                "columns",
                json!(["label", "label"]),
                TransferPageError::Columns,
            ),
            ("rows", json!([["short"]]), TransferPageError::RowWidth),
            ("rows", json!([[42, "text"]]), TransferPageError::Shape),
            ("rows", json!([["text", null]]), TransferPageError::Shape),
            ("snapshot", json!(""), TransferPageError::Snapshot),
            ("extra", json!("private fixture"), TransferPageError::Shape),
        ] {
            let mut page = fixture(json!([]), None, true);
            page[field] = value;
            assert_eq!(decode(page).err(), Some(expected), "{field}");
        }

        for field in [
            "format",
            "columns",
            "rows",
            "snapshot",
            "next_cursor",
            "completed",
        ] {
            let mut page = fixture(json!([]), None, true);
            page.as_object_mut().unwrap().remove(field);
            assert_eq!(
                decode(page).err(),
                Some(TransferPageError::Shape),
                "{field}"
            );
        }
    }

    #[test]
    fn joins_pages_with_one_header_and_preserves_field_bytes() {
        let columns = schema();
        let first = decode(fixture(
            json!([["a,b", "\"é\"\r\nline\rline\n"]]),
            Some("p2"),
            false,
        ))
        .unwrap();
        let second = decode_page(
            fixture(json!([["", "last"]]), None, true),
            &columns,
            Some(&first.snapshot),
            first.next_cursor.as_deref(),
            1,
            1024,
        )
        .unwrap();

        let mut output = encode_header(&columns, 12).unwrap();
        output.extend_from_slice(&first.bytes);
        output.extend_from_slice(&second.bytes);
        assert_eq!(first.row_count + second.row_count, 2);
        assert_eq!(
            output,
            "label,note\r\n\"a,b\",\"\"\"é\"\"\r\nline\rline\n\"\r\n\"\",last\r\n".as_bytes()
        );
    }

    #[test]
    fn verifies_multi_megabyte_sequence_with_exact_budgets() {
        let cell = "x".repeat(1024 * 1024);
        let expected = [cell.as_bytes(), b",y\r\n"].concat();
        let columns = schema();
        let mut remaining = expected.len() * 4;
        let mut cursor = None::<String>;
        for next_cursor in [Some("p2"), Some("p3"), Some("p4"), None] {
            let value = fixture(json!([[cell, "y"]]), next_cursor, next_cursor.is_none());
            let page = decode_page(
                value,
                &columns,
                Some("fixture-snapshot"),
                cursor.as_deref(),
                1,
                expected.len().min(remaining),
            )
            .unwrap();
            assert_eq!(page.bytes, expected);
            assert_eq!(page.row_count, 1);
            remaining -= page.bytes.len();
            cursor = page.next_cursor;
        }
        assert_eq!(remaining, 0);
        assert!(cursor.is_none());

        let value = fixture(json!([[cell, "y"]]), None, true);
        assert_eq!(
            decode_page(value.clone(), &columns, None, None, 1, expected.len() - 1).err(),
            Some(TransferPageError::ByteLimit),
        );
        assert_eq!(
            decode_page(value, &columns, None, None, 0, expected.len()).err(),
            Some(TransferPageError::RowLimit),
        );
    }

    #[test]
    fn enforces_termination_progress_and_snapshot() {
        let columns = schema();
        for (cursor, completed) in [
            (None, false),
            (Some("p2"), true),
            (Some(""), false),
            (Some("p1"), false),
        ] {
            assert_eq!(
                decode_page(
                    fixture(json!([]), cursor, completed),
                    &columns,
                    None,
                    Some("p1"),
                    0,
                    0
                )
                .err(),
                Some(TransferPageError::Termination),
            );
        }
        let empty = decode_page(
            fixture(json!([]), Some("p2"), false),
            &columns,
            None,
            Some("p1"),
            0,
            0,
        )
        .unwrap();
        assert_eq!(empty.next_cursor.as_deref(), Some("p2"));
        assert_eq!(empty.row_count, 0);
        assert!(empty.bytes.is_empty());
        assert_eq!(
            decode_page(
                fixture(json!([]), None, true),
                &columns,
                Some("different"),
                Some("p2"),
                0,
                0
            )
            .err(),
            Some(TransferPageError::Snapshot),
        );
        assert!(decode_page(
            fixture(json!([]), None, true),
            &columns,
            Some(&empty.snapshot),
            Some("p2"),
            0,
            0
        )
        .is_ok());
    }
}
