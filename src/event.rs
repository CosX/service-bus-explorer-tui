use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::time::Duration;

use crate::app::{
    ActiveModal, App, ClearScope, Command, FocusPanel, MessageTab, MetricsAvailability,
};
use crate::client::models::EntityType;
use crate::event_modal;

const BG_BUSY_MSG: &str = "A background operation is in progress...";

/// Poll for input events and process them against app state.
/// Returns true if the app should continue running.
pub fn handle_events(app: &mut App) -> anyhow::Result<bool> {
    if event::poll(Duration::from_millis(100))? {
        match event::read()? {
            Event::Key(key) => {
                // On Windows, crossterm emits both Press and Release events.
                // Only handle Press to avoid processing each keystroke twice.
                if key.kind == KeyEventKind::Press {
                    return Ok(handle_key(app, key));
                }
            }
            Event::Mouse(mouse) => crate::mouse::handle(app, mouse),
            _ => {}
        }
    }
    Ok(app.running)
}

/// Route one key press. Also used by mouse handling to replay clicks as keys.
/// Returns true if the app should continue running.
pub fn handle_key(app: &mut App, key: KeyEvent) -> bool {
    // If a background operation is running, Esc cancels it
    if app.bg_running && key.code == KeyCode::Esc {
        app.cancel_bg();
        app.set_status("Cancelling...");
        return app.running;
    }

    // The text-selection view owns the keyboard until it is closed.
    if app.body_select_mode {
        handle_body_select_input(app, key);
        return app.running;
    }

    // If a modal is open, route to modal handler
    if app.modal != ActiveModal::None {
        event_modal::handle_modal_input(app, key);
        return app.running;
    }

    // If inline editing is active, skip global keys — route directly to panel handler
    if app.detail_editing {
        handle_message_input(app, key);
        return app.running;
    }

    // Global keys
    match key.code {
        KeyCode::Char('q') if key.modifiers.is_empty() => {
            app.running = false;
            return false;
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => {
            app.running = false;
            return false;
        }
        KeyCode::Char('?') => {
            app.help_scroll = 0;
            app.modal = ActiveModal::Help;
            return true;
        }
        KeyCode::Char('c') if key.modifiers.is_empty() => {
            if app.bg_running {
                app.set_status("A background operation is in progress. Press Esc to cancel first.");
            } else if app.management.is_none() {
                // Open connection flow
                app.input_buffer.clear();
                app.input_cursor = 0;
                if app.config.connections.is_empty() {
                    app.modal = ActiveModal::ConnectionModeSelect;
                } else {
                    app.modal = ActiveModal::ConnectionList;
                }
            } else {
                // Already connected — open switch modal
                app.modal = ActiveModal::ConnectionSwitch;
            }
            return true;
        }
        KeyCode::Tab => {
            app.focus = match app.focus {
                FocusPanel::Tree => FocusPanel::Detail,
                FocusPanel::Detail => FocusPanel::Messages,
                FocusPanel::Messages => FocusPanel::Tree,
            };
            return true;
        }
        KeyCode::BackTab => {
            app.focus = match app.focus {
                FocusPanel::Tree => FocusPanel::Messages,
                FocusPanel::Detail => FocusPanel::Tree,
                FocusPanel::Messages => FocusPanel::Detail,
            };
            return true;
        }
        _ => {}
    }

    // Panel-specific keys
    match app.focus {
        FocusPanel::Tree => handle_tree_input(app, key),
        FocusPanel::Detail => handle_detail_input(app, key),
        FocusPanel::Messages => handle_message_input(app, key),
    }
    app.running
}

fn handle_tree_input(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => {
            move_selection_up(&mut app.tree_selected);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            move_selection_down(&mut app.tree_selected, app.flat_nodes.len());
        }
        KeyCode::Home | KeyCode::Char('g') => {
            app.tree_selected = 0;
        }
        KeyCode::End | KeyCode::Char('G') => {
            if !app.flat_nodes.is_empty() {
                app.tree_selected = app.flat_nodes.len() - 1;
            }
        }
        KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
            // Toggle expand for folders, or select entity
            if !app.flat_nodes.is_empty() {
                let node = &app.flat_nodes[app.tree_selected];
                if node.has_children {
                    app.toggle_expand();
                }
            }
        }
        KeyCode::Left | KeyCode::Char('h') => {
            // Collapse current node
            if !app.flat_nodes.is_empty() {
                let node = &app.flat_nodes[app.tree_selected];
                if node.expanded && node.has_children {
                    app.toggle_expand();
                }
            }
        }
        // 'r' = refresh (handled async in main loop via flag)
        KeyCode::Char('r') | KeyCode::F(5) => {
            if !block_if_bg_running(app, BG_BUSY_MSG) {
                app.last_refresh = Some(std::time::Instant::now());
                app.request(Command::Refresh, "Refreshing...");
                // Trigger async refresh — handled in main loop
            }
        }
        // 't' = toggle auto-refresh timer
        KeyCode::Char('t') => {
            app.auto_refresh_enabled = !app.auto_refresh_enabled;
            if app.auto_refresh_enabled {
                if app.config.settings.auto_refresh_secs == 0 {
                    app.config.settings.auto_refresh_secs =
                        crate::config::default_auto_refresh_secs();
                }
                app.last_refresh = Some(std::time::Instant::now());
                app.set_status(format!(
                    "Auto-refresh enabled (every {}s)",
                    app.config.settings.auto_refresh_secs
                ));
            } else {
                app.set_status("Auto-refresh disabled");
            }
        }
        // 'm' = toggle Azure Monitor metrics (or retry a failed resolution)
        KeyCode::Char('m') => match app.metrics {
            MetricsAvailability::Available => {
                app.metrics_enabled = !app.metrics_enabled;
                app.entity_metrics = None;
                // An explicit toggle is a request to try again now.
                app.metrics_failure = None;
                if app.metrics_enabled {
                    app.set_status(format!("Metrics enabled ({})", app.metrics_window.label()));
                } else {
                    app.set_status("Metrics disabled");
                }
            }
            // A failed resolution is retried rather than being a dead end for
            // the rest of the connection.
            MetricsAvailability::Failed(_) => {
                app.metrics = MetricsAvailability::RetryRequested;
                app.set_status("Resolving namespace resource ID...");
            }
            ref state => {
                let reason = state.unavailable_reason();
                app.set_status(reason);
            }
        },
        // 'M' = cycle metrics time window
        KeyCode::Char('M') => {
            if app.metrics.is_available() {
                app.metrics_window = app.metrics_window.next();
                app.entity_metrics = None;
                app.metrics_failure = None;
                app.set_status(format!("Metrics window: {}", app.metrics_window.label()));
            } else {
                let reason = app.metrics.unavailable_reason();
                app.set_status(reason);
            }
        }
        // 'V' = open metrics detail overlay
        KeyCode::Char('V') => {
            if !app.metrics.is_available() {
                let reason = app.metrics.unavailable_reason();
                app.set_status(reason);
            } else if !app.metrics_enabled {
                app.set_status("Metrics are disabled — press m to enable");
            } else if app.entity_metrics.is_some() {
                app.modal = ActiveModal::MetricsDetail;
            } else {
                app.set_status("No metrics loaded — select a queue or topic first");
            }
        }
        // 's' = send message to selected entity
        KeyCode::Char('s') => {
            if !block_if_bg_running(app, BG_BUSY_MSG) {
                if let Some((_, entity_type)) = app.selected_entity() {
                    match entity_type {
                        EntityType::Queue | EntityType::Topic => {
                            app.init_send_form();
                        }
                        _ => {
                            app.set_status("Select a queue or topic to send messages");
                        }
                    }
                }
            }
        }
        // 'p' = peek messages — prompt for count
        KeyCode::Char('p') => {
            if !block_if_bg_running(app, BG_BUSY_MSG) {
                if let Some((_, entity_type)) = app.selected_entity() {
                    match entity_type {
                        EntityType::Queue | EntityType::Subscription => {
                            app.input_buffer = app.config.settings.peek_count.to_string();
                            app.input_cursor = app.input_buffer.len();
                            app.modal = ActiveModal::PeekCountInput;
                            app.peek_dlq = false;
                        }
                        _ => {
                            app.set_status("Select a queue or subscription to peek messages");
                        }
                    }
                }
            }
        }
        // 'n' = new entity
        KeyCode::Char('n') => {
            if !block_if_bg_running(app, BG_BUSY_MSG) && !app.flat_nodes.is_empty() {
                let node = &app.flat_nodes[app.tree_selected];
                match node.entity_type {
                    EntityType::QueueFolder | EntityType::Queue => {
                        app.init_create_queue_form();
                    }
                    EntityType::TopicFolder | EntityType::Topic => {
                        app.init_create_topic_form();
                    }
                    EntityType::SubscriptionFolder | EntityType::Subscription => {
                        // Find the parent topic name
                        let topic = event_modal::find_parent_topic(app);
                        if let Some(topic_name) = topic {
                            app.init_create_subscription_form(&topic_name);
                        }
                    }
                    _ => {
                        app.set_status("Navigate to a queue/topic folder to create entities");
                    }
                }
            }
        }
        // 'x' = delete selected entity
        KeyCode::Char('x') => {
            if !block_if_bg_running(app, BG_BUSY_MSG) {
                if let Some((
                    path,
                    entity_type
                    @ (EntityType::Queue | EntityType::Topic | EntityType::Subscription),
                )) = app.selected_entity()
                {
                    let _ = entity_type;
                    let path = path.to_string();
                    app.modal = ActiveModal::ConfirmDelete(path);
                    app.input_buffer.clear();
                }
            }
        }
        // 'd' = peek dead-letter queue for selected entity
        KeyCode::Char('d') => {
            if !block_if_bg_running(app, BG_BUSY_MSG) {
                if let Some((_, entity_type)) = app.selected_entity() {
                    match entity_type {
                        EntityType::Queue | EntityType::Subscription | EntityType::Topic => {
                            app.input_buffer = app.config.settings.peek_count.to_string();
                            app.input_cursor = app.input_buffer.len();
                            app.modal = ActiveModal::PeekCountInput;
                            app.peek_dlq = true;
                        }
                        _ => {
                            app.set_status(
                                "Select a queue, topic, or subscription to peek its DLQ",
                            );
                        }
                    }
                }
            }
        }
        // 'P' (shift+p) = clear entity (choose delete or resend)
        KeyCode::Char('P') => {
            if !block_if_bg_running(app, BG_BUSY_MSG) {
                // Folder nodes carry no path, so read the node directly rather
                // than going through `selected_entity()`.
                let scope =
                    app.flat_nodes
                        .get(app.tree_selected)
                        .and_then(|node| match node.entity_type {
                            EntityType::Queue | EntityType::Subscription => {
                                Some(ClearScope::Entity(node.path.clone()))
                            }
                            EntityType::Topic => Some(ClearScope::Topic(node.path.clone())),
                            EntityType::QueueFolder => Some(ClearScope::AllQueues),
                            EntityType::TopicFolder => Some(ClearScope::AllTopics),
                            _ => None,
                        });
                match scope {
                    Some(scope) if app.management.is_some() => {
                        app.modal = ActiveModal::ClearOptions { scope };
                    }
                    Some(_) => app.set_status("Not connected"),
                    None => app.set_status(
                        "Select a queue, topic, subscription, or the Queues/Topics folder to clear",
                    ),
                }
            }
        }
        // 'L' (shift+l) = purge DLQ for entire namespace
        KeyCode::Char('L') => {
            if !block_if_bg_running(app, BG_BUSY_MSG) {
                if app.management.is_some() {
                    app.modal = ActiveModal::ConfirmPurgeAllDlq;
                } else {
                    app.set_status("Not connected");
                }
            }
        }
        // 'f' = edit subscription SQL filter rule
        KeyCode::Char('f') => {
            if block_if_bg_running(app, BG_BUSY_MSG) {
                return;
            }
            if let Some((_, entity_type)) = app.selected_entity() {
                if *entity_type == EntityType::Subscription {
                    app.request(
                        Command::LoadSubscriptionFilter,
                        "Loading subscription filters...",
                    );
                } else {
                    app.set_status("Select a subscription to edit its filter");
                }
            }
        }
        _ => {}
    }
}

fn handle_detail_input(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Char('1') => {
            app.message_tab = MessageTab::Messages;
            app.focus = FocusPanel::Messages;
        }
        KeyCode::Char('2') => {
            app.message_tab = MessageTab::DeadLetter;
            app.focus = FocusPanel::Messages;
        }
        _ => {}
    }
}

fn handle_message_input(app: &mut App, key: KeyEvent) {
    // If inline editing is active, route to the field editor
    if app.detail_editing {
        event_modal::handle_detail_edit_input(app, key);
        return;
    }

    // ── Search bar input intercept ──
    if app.message_search_active {
        match key.code {
            KeyCode::Esc => {
                app.clear_message_filter();
                return;
            }
            KeyCode::Enter => {
                // Close search bar but keep filter active
                app.message_search_active = false;
                return;
            }
            KeyCode::Char(c) => {
                app.message_search_query
                    .insert(app.message_search_cursor, c);
                app.message_search_cursor += c.len_utf8();
                app.apply_message_filter();
                return;
            }
            KeyCode::Backspace => {
                if app.message_search_cursor > 0 {
                    let prev = app.message_search_query[..app.message_search_cursor]
                        .chars()
                        .last()
                        .map_or(0, |c| c.len_utf8());
                    app.message_search_cursor -= prev;
                    app.message_search_query.remove(app.message_search_cursor);
                    app.apply_message_filter();
                }
                return;
            }
            KeyCode::Left => {
                if app.message_search_cursor > 0 {
                    let prev = app.message_search_query[..app.message_search_cursor]
                        .chars()
                        .last()
                        .map_or(0, |c| c.len_utf8());
                    app.message_search_cursor -= prev;
                }
                return;
            }
            KeyCode::Right => {
                if app.message_search_cursor < app.message_search_query.len() {
                    let next = app.message_search_query[app.message_search_cursor..]
                        .chars()
                        .next()
                        .map_or(0, |c| c.len_utf8());
                    app.message_search_cursor += next;
                }
                return;
            }
            // j/k/Up/Down fall through to normal navigation below
            KeyCode::Up | KeyCode::Down => {}
            _ => return,
        }
    }

    let filtered_len = app.message_filtered_indices.len();

    match key.code {
        KeyCode::Up | KeyCode::Char('k') => {
            // Scroll body when viewing message detail, else navigate list
            if app.selected_message_detail.is_some() {
                app.detail_body_scroll = app.detail_body_scroll.saturating_sub(1);
            } else {
                move_selection_up(&mut app.message_selected);
            }
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if app.selected_message_detail.is_some() {
                app.detail_body_scroll = app.detail_body_scroll.saturating_add(1);
            } else {
                move_selection_down(&mut app.message_selected, filtered_len);
            }
        }
        KeyCode::Enter => {
            // Show message detail — map through filtered indices
            let msgs = match app.message_tab {
                MessageTab::Messages => &app.messages,
                MessageTab::DeadLetter => &app.dlq_messages,
            };
            let real_idx = app
                .message_filtered_indices
                .get(app.message_selected)
                .copied();
            if let Some(msg) = real_idx.and_then(|i| msgs.get(i)) {
                app.selected_message_detail = Some(msg.clone());
                app.detail_body_scroll = 0;
                app.body_raw_mode = false;
            }
        }
        KeyCode::Char('1') => {
            app.message_tab = MessageTab::Messages;
            app.message_selected = 0;
            app.clear_message_filter();
        }
        KeyCode::Char('2') => {
            app.message_tab = MessageTab::DeadLetter;
            app.message_selected = 0;
            app.clear_message_filter();
        }
        // / = Filter messages
        KeyCode::Char('/') => {
            if app.selected_message_detail.is_none() {
                let has_messages = match app.message_tab {
                    MessageTab::Messages => !app.messages.is_empty(),
                    MessageTab::DeadLetter => !app.dlq_messages.is_empty(),
                };
                if has_messages {
                    app.message_search_active = true;
                    app.message_search_cursor = app.message_search_query.len();
                }
            }
        }
        // R = Bulk resend from DLQ back to main entity
        KeyCode::Char('R') => {
            if block_if_bg_running(app, BG_BUSY_MSG) {
                return;
            }
            if app.message_tab == MessageTab::DeadLetter {
                if let Some((path, entity_type)) = app.selected_entity() {
                    let base_path = path.to_string();
                    match entity_type {
                        EntityType::Queue | EntityType::Subscription | EntityType::Topic => {
                            let is_topic = *entity_type == EntityType::Topic;
                            let count = app.dlq_messages.len() as u32;
                            if count > 0 {
                                app.modal = ActiveModal::ConfirmBulkResend {
                                    entity_path: base_path,
                                    count,
                                    is_topic,
                                };
                            } else {
                                app.set_status("No DLQ messages to resend");
                            }
                        }
                        _ => {
                            app.set_status(
                                "Select a queue, topic, or subscription to resend DLQ messages",
                            );
                        }
                    }
                }
            } else {
                app.set_status("Switch to DLQ tab (2) to resend dead-letter messages");
            }
        }
        // D = Bulk delete visible messages
        KeyCode::Char('D') => {
            if !block_if_bg_running(app, BG_BUSY_MSG) {
                if let Some((path, entity_type)) = app.selected_entity() {
                    match entity_type {
                        EntityType::Queue | EntityType::Subscription | EntityType::Topic => {
                            let is_dlq = app.message_tab == MessageTab::DeadLetter;
                            let is_topic = *entity_type == EntityType::Topic;
                            let msgs = if is_dlq {
                                &app.dlq_messages
                            } else {
                                &app.messages
                            };
                            let count = msgs.len() as u32;
                            if count > 0 {
                                app.modal = ActiveModal::ConfirmBulkDelete {
                                    entity_path: path.to_string(),
                                    count,
                                    is_dlq,
                                    is_topic,
                                };
                            } else {
                                app.set_status("No messages to delete");
                            }
                        }
                        _ => {
                            app.set_status("Select a queue, topic, or subscription");
                        }
                    }
                }
            }
        }
        // x = Delete single selected message
        KeyCode::Char('x') => {
            if !block_if_bg_running(app, BG_BUSY_MSG) {
                let is_dlq = app.message_tab == MessageTab::DeadLetter;
                let msg = if app.selected_message_detail.is_some() {
                    app.selected_message_detail.clone()
                } else {
                    let msgs = if is_dlq {
                        &app.dlq_messages
                    } else {
                        &app.messages
                    };
                    let real_idx = app
                        .message_filtered_indices
                        .get(app.message_selected)
                        .copied();
                    real_idx.and_then(|i| msgs.get(i).cloned())
                };
                if let Some(msg) = msg {
                    if let Some(seq) = msg.broker_properties.sequence_number {
                        if let Some((path, _)) = app.selected_entity() {
                            let entity_path = if is_dlq {
                                msg.source_entity
                                    .clone()
                                    .unwrap_or_else(|| path.to_string())
                            } else {
                                path.to_string()
                            };
                            app.modal = ActiveModal::ConfirmSingleDelete {
                                entity_path,
                                sequence_number: seq,
                                is_dlq,
                            };
                        }
                    } else {
                        app.set_status("Message has no sequence number");
                    }
                } else {
                    app.set_status("No message selected");
                }
            }
        }
        // e = Edit & resend selected message
        KeyCode::Char('e') => {
            if app.selected_message_detail.is_some() {
                // Enter inline WYSIWYG edit mode
                app.init_detail_edit();
            } else {
                // No detail open — use list selection and enter inline edit
                let real_idx = app
                    .message_filtered_indices
                    .get(app.message_selected)
                    .copied();
                let msg = real_idx.and_then(|i| match app.message_tab {
                    MessageTab::Messages => app.messages.get(i).cloned(),
                    MessageTab::DeadLetter => app.dlq_messages.get(i).cloned(),
                });
                if let Some(msg) = msg {
                    app.selected_message_detail = Some(msg);
                    app.init_detail_edit();
                } else {
                    app.set_status("No message selected");
                }
            }
        }
        // C = Copy message to different connection/entity
        KeyCode::Char('C') => {
            if !block_if_bg_running(app, BG_BUSY_MSG) {
                // Clone all necessary data before any mutations
                let real_idx = app
                    .message_filtered_indices
                    .get(app.message_selected)
                    .copied();
                let msg = if app.selected_message_detail.is_some() {
                    app.selected_message_detail.clone()
                } else {
                    real_idx.and_then(|i| match app.message_tab {
                        MessageTab::Messages => app.messages.get(i).cloned(),
                        MessageTab::DeadLetter => app.dlq_messages.get(i).cloned(),
                    })
                };
                let has_connections = !app.config.connections.is_empty();
                let entity_path = app.selected_entity().map(|(path, _)| path.to_string());

                if let Some(message) = msg {
                    if !has_connections {
                        app.set_error("No saved connections available. Add a connection first.");
                    } else if let Some(path) = entity_path {
                        app.copy_source_message = Some(message);
                        app.copy_source_entity = Some(path);
                        app.input_field_index = 0;
                        app.copy_connection_list_state.select(Some(0));
                        app.modal = ActiveModal::CopySelectConnection;
                    }
                } else {
                    app.set_status("No message selected");
                }
            }
        }
        KeyCode::Esc => {
            if app.selected_message_detail.is_some() {
                app.selected_message_detail = None;
                app.detail_body_scroll = 0;
                app.body_raw_mode = false;
            } else if !app.message_search_query.is_empty() {
                // Clear active filter when pressing Esc in list view
                app.clear_message_filter();
            }
        }
        // z = Full-screen body for terminal text selection
        KeyCode::Char('z') if app.selected_message_detail.is_some() => {
            app.body_select_mode = true;
            app.detail_body_scroll = 0;
        }
        // f = Toggle raw/formatted body
        KeyCode::Char('f') if app.selected_message_detail.is_some() => {
            app.body_raw_mode = !app.body_raw_mode;
            app.detail_body_scroll = 0;
        }
        // F3 = copy the message (properties + body) as JSON
        KeyCode::F(3) => copy_message(app, CopyMode::Message),
        // F4 = copy the body as shown (formatted or raw)
        KeyCode::F(4) => copy_message(app, CopyMode::Body),
        _ => {}
    }
}

/// Keys in the full-screen body view. Only scrolling, the raw/formatted
/// toggle and leaving; everything else is ignored so nothing happens unseen.
fn handle_body_select_input(app: &mut App, key: KeyEvent) {
    const PAGE: u16 = 10;
    match key.code {
        KeyCode::Esc | KeyCode::Char('z') | KeyCode::Char('q') => {
            app.body_select_mode = false;
            app.detail_body_scroll = 0;
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => {
            app.running = false;
        }
        KeyCode::Up | KeyCode::Char('k') => {
            app.detail_body_scroll = app.detail_body_scroll.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            app.detail_body_scroll = app.detail_body_scroll.saturating_add(1);
        }
        KeyCode::PageUp => app.detail_body_scroll = app.detail_body_scroll.saturating_sub(PAGE),
        KeyCode::PageDown => app.detail_body_scroll = app.detail_body_scroll.saturating_add(PAGE),
        KeyCode::Home | KeyCode::Char('g') => app.detail_body_scroll = 0,
        // Clamped to the last page by the renderer.
        KeyCode::End | KeyCode::Char('G') => app.detail_body_scroll = u16::MAX,
        KeyCode::Char('f') => {
            app.body_raw_mode = !app.body_raw_mode;
            app.detail_body_scroll = 0;
        }
        KeyCode::F(3) => copy_message(app, CopyMode::Message),
        KeyCode::F(4) => copy_message(app, CopyMode::Body),
        _ => {}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyMode {
    /// Properties and body as JSON.
    Message,
    /// The body as the detail view shows it.
    Body,
}

/// The message on screen: the open detail view, else the selected row.
fn message_on_screen(app: &App) -> Option<&crate::client::models::ReceivedMessage> {
    if let Some(msg) = app.selected_message_detail.as_ref() {
        return Some(msg);
    }
    let index = *app.message_filtered_indices.get(app.message_selected)?;
    match app.message_tab {
        MessageTab::Messages => app.messages.get(index),
        MessageTab::DeadLetter => app.dlq_messages.get(index),
    }
}

/// The text F3/F4 put on the clipboard. Always paste-safe: message content is
/// untrusted, and a pasted control character can run a shell command.
fn copy_text_for(app: &App, mode: CopyMode) -> Result<String, String> {
    let msg = message_on_screen(app).ok_or("No message selected")?;
    let text = match mode {
        CopyMode::Message => msg
            .to_clipboard_json()
            .map_err(|e| format!("Could not serialize message: {e}"))?,
        CopyMode::Body if !msg.body_is_text() => {
            return Err("Body is binary; F3 copies it as base64".into());
        }
        CopyMode::Body => crate::body_format::pretty_print_body(&msg.body, app.body_raw_mode),
    };
    Ok(crate::clipboard::paste_safe(&text))
}

fn copy_message(app: &mut App, mode: CopyMode) {
    let text = match copy_text_for(app, mode) {
        Ok(text) => text,
        Err(e) => {
            app.set_toast(e, 5);
            return;
        }
    };
    let what = match mode {
        CopyMode::Message => "message",
        CopyMode::Body => "body",
    };
    match crate::clipboard::copy_text(&text) {
        Ok(crate::clipboard::CopyOutcome::Native) => {
            app.set_toast(format!("Copied {what} ({} bytes)", text.len()), 5);
        }
        // OSC 52 is fire-and-forget: say what happened, not that it worked.
        Ok(crate::clipboard::CopyOutcome::Terminal) => app.set_toast(
            format!("Sent {what} to the terminal clipboard (OSC 52); paste to check"),
            8,
        ),
        Err(e) => app.set_error(format!("Copy failed: {e}")),
    }
}

fn block_if_bg_running(app: &mut App, message: &str) -> bool {
    if app.bg_running {
        app.set_status(message);
        true
    } else {
        false
    }
}

fn move_selection_up(selected: &mut usize) {
    if *selected > 0 {
        *selected -= 1;
    }
}

fn move_selection_down(selected: &mut usize, len: usize) {
    if *selected + 1 < len {
        *selected += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use std::time::Instant;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn new_app_on_tree() -> App {
        let mut app = App::new();
        app.focus = FocusPanel::Tree;
        app
    }

    #[test]
    fn toggle_auto_refresh_enables_when_disabled() {
        let mut app = new_app_on_tree();
        app.auto_refresh_enabled = false;
        app.config.settings.auto_refresh_secs = 30;
        app.last_refresh = None;

        handle_tree_input(&mut app, press(KeyCode::Char('t')));

        assert!(app.auto_refresh_enabled);
        assert!(app.last_refresh.is_some());
        assert!(app.status_message.contains("Auto-refresh enabled"));
        assert!(app.status_message.contains("30"));
    }

    #[test]
    fn toggle_auto_refresh_disables_when_enabled() {
        let mut app = new_app_on_tree();
        app.auto_refresh_enabled = true;
        app.config.settings.auto_refresh_secs = 30;
        app.last_refresh = Some(Instant::now());

        handle_tree_input(&mut app, press(KeyCode::Char('t')));

        assert!(!app.auto_refresh_enabled);
        assert_eq!(app.status_message, "Auto-refresh disabled");
    }

    #[test]
    fn toggle_auto_refresh_roundtrip() {
        let mut app = new_app_on_tree();
        app.auto_refresh_enabled = false;
        app.config.settings.auto_refresh_secs = 30;

        // Enable
        handle_tree_input(&mut app, press(KeyCode::Char('t')));
        assert!(app.auto_refresh_enabled);

        // Disable
        handle_tree_input(&mut app, press(KeyCode::Char('t')));
        assert!(!app.auto_refresh_enabled);
    }

    #[test]
    fn toggle_auto_refresh_resets_last_refresh_on_enable() {
        let mut app = new_app_on_tree();
        app.auto_refresh_enabled = false;
        app.config.settings.auto_refresh_secs = 30;
        // Simulate stale last_refresh from a previous enable/disable cycle.
        // Use checked_sub to avoid overflow on Windows where Instant can't
        // go below the system boot time (fresh CI runners may have < 999s uptime).
        app.last_refresh = Some(
            Instant::now()
                .checked_sub(std::time::Duration::from_secs(999))
                .unwrap_or(Instant::now()),
        );

        handle_tree_input(&mut app, press(KeyCode::Char('t')));

        let last = app.last_refresh.unwrap();
        // last_refresh should be very recent (within 1s)
        assert!(last.elapsed().as_secs() < 1);
    }

    #[test]
    fn toggle_auto_refresh_sets_default_when_secs_zero() {
        let mut app = new_app_on_tree();
        app.auto_refresh_enabled = false;
        app.config.settings.auto_refresh_secs = 0;

        handle_tree_input(&mut app, press(KeyCode::Char('t')));

        assert!(app.auto_refresh_enabled);
        assert_eq!(
            app.config.settings.auto_refresh_secs,
            crate::config::default_auto_refresh_secs()
        );
        assert!(app.status_message.contains("Auto-refresh enabled"));
        assert!(app.last_refresh.is_some());
    }

    #[test]
    fn help_scrolls_within_bounds_and_other_keys_close_it() {
        let mut app = new_app_on_tree();
        handle_key(&mut app, press(KeyCode::Char('?')));
        assert_eq!(app.modal, ActiveModal::Help);
        app.help_max_scroll = 3;

        for _ in 0..5 {
            handle_key(&mut app, press(KeyCode::Down));
        }
        assert_eq!(app.help_scroll, 3, "clamped to the last page");
        handle_key(&mut app, press(KeyCode::Up));
        assert_eq!(app.help_scroll, 2);
        assert_eq!(app.modal, ActiveModal::Help, "scrolling keeps it open");

        handle_key(&mut app, press(KeyCode::Char('x')));
        assert_eq!(app.modal, ActiveModal::None);

        handle_key(&mut app, press(KeyCode::Char('?')));
        assert_eq!(app.help_scroll, 0, "reopening starts at the top");
    }

    #[test]
    fn manual_refresh_sets_last_refresh() {
        let mut app = new_app_on_tree();
        app.last_refresh = None;

        handle_tree_input(&mut app, press(KeyCode::Char('r')));

        assert!(app.last_refresh.is_some());
        assert_eq!(app.pending_command, Some(Command::Refresh));
    }

    #[test]
    fn manual_refresh_blocked_while_bg_running() {
        let mut app = new_app_on_tree();
        app.bg_running = true;
        app.last_refresh = None;

        handle_tree_input(&mut app, press(KeyCode::Char('r')));

        // last_refresh should NOT be set when blocked
        assert!(app.last_refresh.is_none());
        assert_eq!(app.status_message, BG_BUSY_MSG);
    }

    fn app_viewing_message() -> App {
        use crate::client::models::{BrokerProperties, ReceivedMessage};
        let mut app = App::new();
        app.focus = FocusPanel::Messages;
        app.selected_message_detail = Some(ReceivedMessage::new(
            b"{\"a\":1}".to_vec(),
            BrokerProperties::default(),
            vec![],
        ));
        app
    }

    #[test]
    fn z_opens_body_select_view_and_esc_returns_to_detail() {
        let mut app = app_viewing_message();
        handle_key(&mut app, press(KeyCode::Char('z')));
        assert!(app.body_select_mode);

        handle_key(&mut app, press(KeyCode::Esc));
        assert!(!app.body_select_mode);
        assert!(
            app.selected_message_detail.is_some(),
            "Esc leaves the selection view, not the message"
        );
    }

    #[test]
    fn body_select_view_swallows_other_keys() {
        let mut app = app_viewing_message();
        app.body_select_mode = true;
        let focus = app.focus;

        handle_key(&mut app, press(KeyCode::Tab));
        handle_key(&mut app, press(KeyCode::Char('?')));
        assert!(app.body_select_mode);
        assert_eq!(app.focus, focus);
        assert_eq!(app.modal, ActiveModal::None);

        handle_key(&mut app, press(KeyCode::PageDown));
        assert_eq!(app.detail_body_scroll, 10);
        assert!(
            handle_key(&mut app, press(KeyCode::Char('q'))),
            "q closes the view, not the app"
        );
        assert!(!app.body_select_mode);
    }

    #[test]
    fn z_without_open_message_does_nothing() {
        let mut app = App::new();
        app.focus = FocusPanel::Messages;
        handle_key(&mut app, press(KeyCode::Char('z')));
        assert!(!app.body_select_mode);
    }

    fn app_with_peeked(bodies: &[&[u8]]) -> App {
        use crate::client::models::{BrokerProperties, ReceivedMessage};
        let mut app = App::new();
        app.focus = FocusPanel::Messages;
        app.messages = bodies
            .iter()
            .map(|b| ReceivedMessage::new(b.to_vec(), BrokerProperties::default(), vec![]))
            .collect();
        app.message_filtered_indices = (0..app.messages.len()).collect();
        app
    }

    #[test]
    fn copy_takes_the_selected_row_or_the_open_detail() {
        let mut app = app_with_peeked(&[b"first", b"second"]);
        app.message_selected = 1;
        assert_eq!(copy_text_for(&app, CopyMode::Body).as_deref(), Ok("second"));

        app.selected_message_detail = Some(app.messages[0].clone());
        assert_eq!(
            copy_text_for(&app, CopyMode::Body).as_deref(),
            Ok("first"),
            "the open detail view is what the user is looking at"
        );
    }

    #[test]
    fn body_copy_follows_raw_toggle_and_is_paste_safe() {
        let mut app = app_with_peeked(&[br#"{"a":1}"#, b"echo hi\rrm -rf ~\x1b[2J"]);
        assert_eq!(
            copy_text_for(&app, CopyMode::Body).as_deref(),
            Ok("{\n  \"a\": 1\n}")
        );
        app.body_raw_mode = true;
        assert_eq!(
            copy_text_for(&app, CopyMode::Body).as_deref(),
            Ok(r#"{"a":1}"#)
        );

        app.message_selected = 1;
        assert_eq!(
            copy_text_for(&app, CopyMode::Body).as_deref(),
            Ok("echo hirm -rf ~[2J"),
            "no carriage return or escape reaches the clipboard"
        );
    }

    #[test]
    fn binary_body_is_refused_for_body_copy() {
        let app = app_with_peeked(&[&[0xff, 0xfe]]);
        assert!(copy_text_for(&app, CopyMode::Body).is_err());
        assert!(copy_text_for(&app, CopyMode::Message).is_ok());
    }

    #[test]
    fn copy_without_messages_reports_nothing_selected() {
        let app = App::new();
        assert_eq!(
            copy_text_for(&app, CopyMode::Message),
            Err("No message selected".to_string())
        );
    }
}
