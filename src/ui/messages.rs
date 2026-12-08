use ratatui::prelude::*;
use ratatui::widgets::*;
use ratatui::Frame;

use crate::app::{App, FocusPanel, MessageTab};
use crate::mouse::Target;
use crossterm::event::KeyCode;

use super::buttons::{render_buttons, Button};

use super::sanitize::{floor_char_boundary, sanitize_for_terminal, value_with_cursor};

pub fn render_messages(frame: &mut Frame, app: &mut App, area: Rect) {
    let is_focused = app.focus == FocusPanel::Messages;
    let border_style = if is_focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    // Tab titles
    let msg_tab_style = if app.message_tab == MessageTab::Messages {
        Style::default().fg(Color::Cyan).bold()
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let dlq_tab_style = if app.message_tab == MessageTab::DeadLetter {
        Style::default().fg(Color::Red).bold()
    } else {
        Style::default().fg(Color::DarkGray)
    };

    let title = Line::from(vec![
        Span::raw(" "),
        Span::styled("[1] Messages", msg_tab_style),
        Span::raw(" | "),
        Span::styled("[2] Dead-letter", dlq_tab_style),
        Span::raw(" "),
    ]);

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(border_style);

    // Tab labels in the title: " [1] Messages | [2] Dead-letter " starting
    // one column in from the border.
    let tab_y = area.y;
    let messages_tab_x = area.x + 2;
    let dlq_tab_x = messages_tab_x + "[1] Messages | ".len() as u16;
    for (x, width, tab) in [
        (
            messages_tab_x,
            "[1] Messages".len() as u16,
            MessageTab::Messages,
        ),
        (
            dlq_tab_x,
            "[2] Dead-letter".len() as u16,
            MessageTab::DeadLetter,
        ),
    ] {
        let right = area.x.saturating_add(area.width).saturating_sub(1);
        if x < right {
            app.hits.add(
                Rect {
                    x,
                    y: tab_y,
                    width: width.min(right - x),
                    height: 1,
                },
                Target::MessageTab(tab),
            );
        }
    }

    // If we have a selected message detail, show it
    if app.selected_message_detail.is_some() {
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if app.detail_editing {
            render_detail_edit(frame, app, inner);
        } else {
            render_detail_readonly(frame, app, inner);
        }
        return;
    }

    let messages = match app.message_tab {
        MessageTab::Messages => &app.messages,
        MessageTab::DeadLetter => &app.dlq_messages,
    };

    if messages.is_empty() {
        let msg = Paragraph::new("No messages. Press 'p' on an entity to peek active messages or press 'd' to peek dead-letter messages.")
            .style(Style::default().fg(Color::DarkGray))
            .block(block);
        frame.render_widget(msg, area);
        return;
    }

    let total_count = messages.len();
    let filtered_indices = &app.message_filtered_indices;

    // Show a "no matches" message when filter excludes everything
    if filtered_indices.is_empty() && !app.message_search_query.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let msg_layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(3), Constraint::Length(1)])
            .split(inner);

        let empty_msg = Paragraph::new("No messages match filter. Press Esc to clear.")
            .style(Style::default().fg(Color::DarkGray));
        frame.render_widget(empty_msg, msg_layout[0]);
        render_search_bar(frame, app, msg_layout[1], total_count);
        return;
    }

    let inner = block.inner(area);

    // Build table rows from filtered indices
    let header = Row::new(vec!["#", "Message ID", "Seq #", "Subject", "Enqueued"])
        .style(Style::default().fg(Color::Yellow).bold())
        .bottom_margin(1);

    let rows: Vec<Row> = filtered_indices
        .iter()
        .enumerate()
        .filter_map(|(display_idx, &orig_idx)| {
            let msg = messages.get(orig_idx)?;
            let style = if display_idx == app.message_selected && is_focused {
                Style::default().bg(Color::DarkGray).fg(Color::White)
            } else {
                Style::default()
            };

            Some(
                Row::new(vec![
                    (orig_idx + 1).to_string(),
                    sanitize_for_terminal(
                        &msg.broker_properties
                            .message_id
                            .clone()
                            .unwrap_or_else(|| "-".to_string()),
                        false,
                    ),
                    msg.broker_properties
                        .sequence_number
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "-".to_string()),
                    sanitize_for_terminal(
                        &msg.broker_properties
                            .label
                            .clone()
                            .unwrap_or_else(|| "-".to_string()),
                        false,
                    ),
                    sanitize_for_terminal(
                        &msg.broker_properties
                            .enqueued_time_utc
                            .clone()
                            .unwrap_or_else(|| "-".to_string()),
                        false,
                    ),
                ])
                .style(style),
            )
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Length(4),
            Constraint::Percentage(30),
            Constraint::Length(10),
            Constraint::Percentage(20),
            Constraint::Percentage(30),
        ],
    )
    .header(header)
    .block(Block::default())
    .column_spacing(1);

    // Persist scroll offset across frames for natural scrolling
    app.message_table_state.select(Some(app.message_selected));

    // Layout: table + hint/search bar
    let msg_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(inner);

    frame.render_widget(block, area);
    frame.render_stateful_widget(table, msg_layout[0], &mut app.message_table_state);
    render_search_bar(frame, app, msg_layout[1], total_count);

    // Data rows start below the header and its one-line margin.
    let rows_area = msg_layout[0];
    let offset = app.message_table_state.offset();
    for row in 2..rows_area.height {
        let index = offset + (row - 2) as usize;
        if index >= app.message_filtered_indices.len() {
            break;
        }
        app.hits.add_row(rows_area, row, Target::MessageRow(index));
    }
}

/// Render the bottom bar of the messages panel: search input, filter indicator, or default hints.
fn render_search_bar(frame: &mut Frame, app: &App, area: Rect, total_count: usize) {
    let filtered_count = app.message_filtered_indices.len();

    if app.message_search_active {
        // Active search input bar
        let cursor_char = "▏";
        let search_cursor =
            floor_char_boundary(&app.message_search_query, app.message_search_cursor);
        let (before, after) = app.message_search_query.split_at(search_cursor);
        let count_info = format!(" ({}/{})", filtered_count, total_count);

        let spans = vec![
            Span::styled("/ ", Style::default().fg(Color::Cyan)),
            Span::raw(before),
            Span::styled(cursor_char, Style::default().fg(Color::Cyan)),
            Span::raw(after),
            Span::styled(count_info, Style::default().fg(Color::DarkGray)),
        ];
        let bar = Paragraph::new(Line::from(spans));
        frame.render_widget(bar, area);
    } else if !app.message_search_query.is_empty() {
        // Filter active but search bar closed — show indicator
        let spans = vec![
            Span::styled("filter: ", Style::default().fg(Color::Cyan)),
            Span::styled(
                format!("\"{}\"", app.message_search_query),
                Style::default().fg(Color::White),
            ),
            Span::styled(
                format!(" ({}/{})", filtered_count, total_count),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled("  /=edit  Esc=clear", Style::default().fg(Color::DarkGray)),
        ];
        let bar = Paragraph::new(Line::from(spans));
        frame.render_widget(bar, area);
    } else {
        // Default hint bar
        let hint_text = if app.message_tab == MessageTab::DeadLetter {
            "/=Filter  R=Resend Peeked  D=Delete Peeked  Enter/dbl-click=View  e=Edit & Resend"
        } else {
            "/=Filter  D=Delete Peeked  Enter/dbl-click=View  e=Edit & Resend"
        };
        let hint = Paragraph::new(hint_text).style(Style::default().fg(Color::DarkGray));
        frame.render_widget(hint, area);
    }
}

fn render_detail_readonly(frame: &mut Frame, app: &mut App, inner: Rect) {
    let msg = app.selected_message_detail.as_ref().unwrap();

    let san = |s: &str| sanitize_for_terminal(s, false);
    let san_ml = |s: &str| sanitize_for_terminal(s, true);

    // Properties table
    let mut props_rows = Vec::new();
    if let Some(ref id) = msg.broker_properties.message_id {
        props_rows.push(Row::new(vec!["Message ID".to_string(), san(id)]));
    }
    if let Some(ref id) = msg.broker_properties.correlation_id {
        props_rows.push(Row::new(vec!["Correlation ID".to_string(), san(id)]));
    }
    if let Some(seq) = msg.broker_properties.sequence_number {
        let seq_str = seq.to_string();
        props_rows.push(Row::new(vec!["Sequence #".to_string(), san(&seq_str)]));
    }
    if let Some(ref t) = msg.broker_properties.enqueued_time_utc {
        props_rows.push(Row::new(vec!["Enqueued".to_string(), san(t)]));
    }
    if let Some(count) = msg.broker_properties.delivery_count {
        let count_str = count.to_string();
        props_rows.push(Row::new(vec![
            "Delivery Count".to_string(),
            san(&count_str),
        ]));
    }
    if let Some(ref label) = msg.broker_properties.label {
        props_rows.push(Row::new(vec!["Label".to_string(), san(label)]));
    }
    if let Some(ref src) = msg.broker_properties.dead_letter_source {
        props_rows.push(Row::new(vec!["DLQ Source".to_string(), san(src)]));
    }
    if let Some(ref reason) = msg.broker_properties.dead_letter_reason {
        props_rows.push(Row::new(vec!["DLQ Reason".to_string(), san(reason)]));
    }
    if let Some(ref desc) = msg.broker_properties.dead_letter_error_description {
        props_rows.push(Row::new(vec!["DLQ Error".to_string(), san(desc)]));
    }
    for (k, v) in &msg.custom_properties {
        props_rows.push(Row::new(vec![san(k), san(v)]));
    }

    let props_height = (props_rows.len() as u16 + 2).max(4); // rows + border

    let detail_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(props_height), Constraint::Min(3)])
        .split(inner);

    let props_table = Table::new(
        props_rows,
        [Constraint::Percentage(30), Constraint::Percentage(70)],
    )
    .block(
        Block::default()
            .title(" Properties (e = edit & resend · x = delete · f = format · z = select text · Esc = close) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Yellow)),
    );
    frame.render_widget(props_table, detail_layout[0]);

    let body = san_ml(&pretty_print_body(&msg.body, app.body_raw_mode));
    let body_lines = body.lines().count() as u16;
    let format_label = if app.body_raw_mode {
        "raw"
    } else {
        "formatted"
    };
    let body_inner = Block::default()
        .title(format!(
            " Body [{}] (f=toggle · z=select text · j/k scroll · Esc close) ",
            format_label
        ))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));
    let body_viewport = body_inner.inner(detail_layout[1]).height;
    // Clamp scroll so we don't scroll past the end
    if body_lines > body_viewport {
        app.detail_body_scroll = app
            .detail_body_scroll
            .min(body_lines.saturating_sub(body_viewport));
    } else {
        app.detail_body_scroll = 0;
    }
    let body_widget = Paragraph::new(body)
        .block(body_inner)
        .wrap(Wrap { trim: false })
        .scroll((app.detail_body_scroll, 0));
    frame.render_widget(body_widget, detail_layout[1]);
}

/// Full-screen body with no borders or other panels, so selecting text with
/// the mouse copies only the body. Mouse capture is off while this is shown.
pub fn render_body_select(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    frame.render_widget(Clear, area);
    let Some(msg) = app.selected_message_detail.as_ref() else {
        return;
    };

    let body = sanitize_for_terminal(&pretty_print_body(&msg.body, app.body_raw_mode), true);
    let footer_height = 1.min(area.height);
    let body_area = Rect {
        height: area.height - footer_height,
        ..area
    };
    let footer_area = Rect {
        y: area.y + body_area.height,
        height: footer_height,
        ..area
    };

    // Clamp scroll against the wrapped height so the last page stays reachable.
    let paragraph = Paragraph::new(body).wrap(Wrap { trim: false });
    let total = paragraph.line_count(body_area.width) as u16;
    app.detail_body_scroll = app
        .detail_body_scroll
        .min(total.saturating_sub(body_area.height));
    frame.render_widget(paragraph.scroll((app.detail_body_scroll, 0)), body_area);

    let footer = Paragraph::new(
        " Select text with the mouse · ↑↓/PgUp/PgDn scroll · f raw/formatted · z/Esc back ",
    )
    .style(Style::default().bg(Color::Blue).fg(Color::White));
    frame.render_widget(footer, footer_area);
}

/// WYSIWYG inline edit view — fields 1..N at top, body (field 0) at bottom.
fn render_detail_edit(frame: &mut Frame, app: &mut App, inner: Rect) {
    let san_ml = |s: &str| sanitize_for_terminal(s, true);

    // input_fields layout:
    //   0: Body
    //   1: Content-Type
    //   2: Message ID
    //   3: Correlation ID
    //   4: Session ID
    //   5: Label
    //   6: TTL
    //   7: Custom Properties
    let prop_field_count = app.input_fields.len().saturating_sub(1); // fields 1..N
    let props_height = (prop_field_count as u16 * 2 + 2).max(4); // rows for prop fields + border

    // Check if source message has DLQ info to show read-only
    let dlq_info: Vec<(&str, String)> = if let Some(ref msg) = app.selected_message_detail {
        let mut info = Vec::new();
        if let Some(ref src) = msg.broker_properties.dead_letter_source {
            info.push(("DLQ Source", src.clone()));
        }
        if let Some(ref reason) = msg.broker_properties.dead_letter_reason {
            info.push(("DLQ Reason", reason.clone()));
        }
        if let Some(ref desc) = msg.broker_properties.dead_letter_error_description {
            info.push(("DLQ Error", desc.clone()));
        }
        info
    } else {
        Vec::new()
    };
    let dlq_height = if dlq_info.is_empty() {
        0u16
    } else {
        dlq_info.len() as u16 + 2 // rows + border
    };

    let detail_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(dlq_height),   // DLQ info (read-only)
            Constraint::Length(props_height), // editable properties
            Constraint::Min(5),               // editable body
            Constraint::Length(1),            // hint bar
        ])
        .split(inner);

    // ── DLQ info (read-only) ──
    if !dlq_info.is_empty() {
        let dlq_block = Block::default()
            .title(" Dead-letter Info ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Red));
        let dlq_inner = dlq_block.inner(detail_layout[0]);
        frame.render_widget(dlq_block, detail_layout[0]);

        let dlq_rows: Vec<Row> = dlq_info
            .iter()
            .map(|(k, v)| Row::new(vec![k.to_string(), v.clone()]))
            .collect();
        let dlq_table = Table::new(
            dlq_rows,
            [Constraint::Percentage(25), Constraint::Percentage(75)],
        );
        frame.render_widget(dlq_table, dlq_inner);
    }

    let props_area = detail_layout[1];
    let body_area = detail_layout[2];
    let hint_area = detail_layout[3];

    // ── Editable properties (fields 1..N) ──
    let props_block = Block::default()
        .title(" Properties (editable) ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    let props_inner = props_block.inner(props_area);
    frame.render_widget(props_block, props_area);

    let prop_constraints: Vec<Constraint> = (1..app.input_fields.len())
        .flat_map(|_| vec![Constraint::Length(1), Constraint::Length(1)])
        .collect();
    let prop_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints(prop_constraints)
        .split(props_inner);

    for field_idx in 1..app.input_fields.len() {
        let (ref label, ref value) = app.input_fields[field_idx];
        let row = (field_idx - 1) * 2;
        let label_row = row;
        let value_row = row + 1;

        if label_row >= prop_layout.len() || value_row >= prop_layout.len() {
            break;
        }

        let is_active = field_idx == app.input_field_index;

        let label_style = if is_active {
            Style::default().fg(Color::Cyan).bold()
        } else {
            Style::default().fg(Color::DarkGray)
        };
        frame.render_widget(
            Paragraph::new(format!("{}:", label)).style(label_style),
            prop_layout[label_row],
        );

        let val_style = if is_active {
            Style::default().fg(Color::White)
        } else {
            Style::default().fg(Color::Gray)
        };
        let display_val = if is_active {
            value_with_cursor(value, app.form_cursor)
        } else {
            sanitize_for_terminal(value, false)
        };
        frame.render_widget(
            Paragraph::new(display_val).style(val_style),
            prop_layout[value_row],
        );
        app.hits
            .add(prop_layout[label_row], Target::FormField(field_idx));
        app.hits
            .add(prop_layout[value_row], Target::FormField(field_idx));
    }

    // ── Editable body (field 0) ──
    let body_is_active = app.input_field_index == 0;
    let body_border_style = if body_is_active {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::Yellow)
    };
    let body_block = Block::default()
        .title(if body_is_active {
            " Body (editing) "
        } else {
            " Body "
        })
        .borders(Borders::ALL)
        .border_style(body_border_style);
    let body_inner = body_block.inner(body_area);
    frame.render_widget(body_block, body_area);
    app.hits.add(body_area, Target::FormField(0));

    if let Some((_, ref body_val)) = app.input_fields.first() {
        let display_body = if body_is_active {
            let cursor = floor_char_boundary(body_val, app.form_cursor);
            let (before, after) = body_val.split_at(cursor);
            san_ml(&format!("{}▏{}", before, after))
        } else {
            san_ml(&pretty_print_body(body_val, false))
        };
        let body_widget = Paragraph::new(display_body)
            .style(Style::default().fg(Color::White))
            .wrap(Wrap { trim: false });

        // Auto-scroll to keep cursor visible
        if body_is_active {
            let cursor_pos = floor_char_boundary(body_val, app.form_cursor);
            let cursor_line = body_val[..cursor_pos].matches('\n').count() as u16;
            let visible = body_inner.height.saturating_sub(1);
            if cursor_line < app.body_scroll {
                app.body_scroll = cursor_line;
            } else if cursor_line >= app.body_scroll + visible.max(1) {
                app.body_scroll = cursor_line.saturating_sub(visible.saturating_sub(1));
            }
            frame.render_widget(body_widget.scroll((app.body_scroll, 0)), body_inner);
        } else {
            app.body_scroll = 0;
            frame.render_widget(body_widget, body_inner);
        }
    }

    // ── Hint bar: key hints on the left, clickable buttons on the right ──
    let hint = Paragraph::new("Tab/click fields · ↑↓←→ navigate · Enter newline (body)")
        .style(Style::default().fg(Color::DarkGray));
    frame.render_widget(hint, hint_area);
    render_buttons(
        frame,
        hint_area,
        &mut app.hits,
        &[
            Button::new("Resend F2", KeyCode::F(2), Color::Green),
            Button::new("Cancel Esc", KeyCode::Esc, Color::Gray),
        ],
        Alignment::Right,
    );
}

fn pretty_print_body(body: &str, raw: bool) -> String {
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
