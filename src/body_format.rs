//! Display formatting for message bodies, shared by the detail view and copy.

/// The body as shown in the detail view: JSON and XML are indented unless
/// `raw` is set. Text that is neither is returned unchanged.
pub fn pretty_print_body(body: &str, raw: bool) -> String {
    if raw {
        return body.to_string();
    }
    // Try JSON first
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(body) {
        if let Ok(pretty) = serde_json::to_string_pretty(&val) {
            return pretty;
        }
    }
    // Try XML
    if body.trim_start().starts_with('<') {
        if let Some(pretty) = pretty_print_xml(body) {
            return pretty;
        }
    }
    body.to_string()
}

fn pretty_print_xml(body: &str) -> Option<String> {
    use quick_xml::events::Event;
    use quick_xml::Reader;
    use quick_xml::Writer;
    use std::io::Cursor;

    let mut reader = Reader::from_str(body);
    let mut writer = Writer::new_with_indent(Cursor::new(Vec::new()), b' ', 2);

    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(event) => {
                if writer.write_event(event).is_err() {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }

    let result = writer.into_inner().into_inner();
    String::from_utf8(result).ok()
}
