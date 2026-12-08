use ratatui::prelude::*;
use ratatui::widgets::*;
use ratatui::Frame;

use crate::app::{ActiveModal, App, FocusPanel};
use crate::mouse::Target;

use super::detail::render_detail;
use super::help::render_help;
use super::messages::render_messages;
use super::metrics_detail::render_metrics_detail;
use super::modals::render_modal;
use super::status_bar::render_status_bar;
use super::tree::render_tree;

pub fn render(frame: &mut Frame, app: &mut App) {
    let size = frame.area();
    app.hits.clear();

    // Text-selection view: the body alone, nothing clickable.
    if app.body_select_mode && app.selected_message_detail.is_some() {
        super::messages::render_body_select(frame, app);
        return;
    }

    // Main layout: [status bar] [body] [keyhints]
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // title bar
            Constraint::Min(10),   // body
            Constraint::Length(1), // status bar
        ])
        .split(size);

    // Title bar: connection on the left, crate version on the right.
    let title = if let Some(ref name) = app.connection_name {
        format!(" Service Bus Explorer — {} ", name)
    } else {
        " Service Bus Explorer — Not Connected ".to_string()
    };
    let version = format!(" v{} ", env!("CARGO_PKG_VERSION"));
    let used = title.chars().count() + version.chars().count();
    let padding = (outer[0].width as usize).saturating_sub(used);
    let title_bar = Paragraph::new(Line::from(vec![
        Span::raw(title),
        Span::raw(" ".repeat(padding)),
        Span::raw(version),
    ]))
    .style(Style::default().bg(Color::Blue).fg(Color::White).bold());
    frame.render_widget(title_bar, outer[0]);

    // Body: [tree | detail+messages]
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(30), // tree
            Constraint::Percentage(70), // right side
        ])
        .split(outer[1]);

    // Right side: [detail | messages]
    let right = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage(40), // detail
            Constraint::Percentage(60), // messages
        ])
        .split(body[1]);

    // Panels are click/scroll targets; rows registered while rendering sit on top.
    app.hits.add(body[0], Target::Panel(FocusPanel::Tree));
    app.hits.add(right[0], Target::Panel(FocusPanel::Detail));
    app.hits.add(right[1], Target::Panel(FocusPanel::Messages));

    // Render panels
    render_tree(frame, app, body[0]);
    render_detail(frame, app, right[0]);
    render_messages(frame, app, right[1]);
    render_status_bar(frame, app, outer[2]);

    // Render modal overlay if active
    if app.modal != ActiveModal::None {
        app.hits.begin_dialog();
        render_modal(frame, app);
    }

    // Render help overlay
    if app.modal == ActiveModal::Help {
        render_help(frame, app);
    }

    // Render metrics detail overlay
    if app.modal == ActiveModal::MetricsDetail {
        render_metrics_detail(frame, app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::models::{BrokerProperties, ReceivedMessage};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn body_select_view_shows_only_the_body() {
        let mut app = App::new();
        app.selected_message_detail = Some(ReceivedMessage::new(
            b"hello body".to_vec(),
            BrokerProperties::default(),
            vec![],
        ));
        app.body_select_mode = true;

        let mut terminal = Terminal::new(TestBackend::new(40, 6)).expect("terminal");
        terminal.draw(|f| render(f, &mut app)).expect("draw");
        let buffer = terminal.backend().buffer();

        let row = |y: u16| -> String {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect()
        };
        assert_eq!(row(0).trim_end(), "hello body", "body starts at column 0");
        for y in 1..buffer.area.height - 1 {
            assert_eq!(row(y).trim(), "", "nothing else beside or below the body");
        }
        assert!(
            app.hits.is_empty(),
            "no click targets in the selection view"
        );
    }
}
