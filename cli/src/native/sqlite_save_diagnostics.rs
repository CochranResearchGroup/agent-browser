// Temporary numeric-only instrumentation for the authorized CDP conversion diagnosis.
// Never format the SQLite message here: trigger text can contain private values.
pub(super) fn document_save_diagnostic(phase: &str, error: &rusqlite::Error) -> String {
    match error.sqlite_error() {
        Some(error) => format!(
            "[DEBUG-cdp-save] phase={phase} sqlite_primary={} sqlite_extended={}",
            error.extended_code & 0xff,
            error.extended_code
        ),
        None => format!("[DEBUG-cdp-save] phase={phase} sqlite_code=unavailable"),
    }
}

pub(super) fn document_save_error(phase: &str, error: &rusqlite::Error) -> String {
    eprintln!("{}", document_save_diagnostic(phase, error));
    format!("browser_runtime_document_save_failed:{error}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn temporary_save_diagnostic_reports_sqlite_codes_without_trigger_text() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE sample(value TEXT); CREATE TRIGGER reject_sample BEFORE INSERT ON sample BEGIN SELECT RAISE(ABORT, 'private-value-must-not-appear'); END;").unwrap();
        let error = connection
            .execute("INSERT INTO sample VALUES ('private-input')", [])
            .unwrap_err();
        assert_eq!(
            document_save_diagnostic("session_upsert", &error),
            "[DEBUG-cdp-save] phase=session_upsert sqlite_primary=19 sqlite_extended=1811"
        );
    }
}
