use std::sync::Arc;

use adw::prelude::*;
use relm4::prelude::*;

use crate::desktop::runner::{LogDelivery, MAX_LOG_LINES};
use crate::i18n::tr;
use crate::qual_workload::WorkloadDelivery;

pub struct LogsPage {
    running: bool,
    logs: LogDelivery,
    log_buffer: gtk::TextBuffer,
    text_view: gtk::TextView,
}

#[derive(Debug)]
pub enum LogsMsg {
    Paint,
    QualAppendBatch(Vec<String>, Arc<WorkloadDelivery>),
    Clear,
    SetRunning(bool),
}

#[relm4::component(pub)]
impl SimpleComponent for LogsPage {
    type Init = LogDelivery;
    type Input = LogsMsg;
    type Output = ();

    view! {
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 0,

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_halign: gtk::Align::End,
                set_margin_top: 6,
                set_margin_end: 6,

                gtk::Button {
                    set_icon_name: "edit-clear-all-symbolic",
                    set_tooltip_text: Some(&tr("Clear logs")),
                    add_css_class: "flat",
                    connect_clicked => LogsMsg::Clear,
                },
            },

            gtk::Revealer {
                set_transition_type: gtk::RevealerTransitionType::SlideDown,
                #[watch]
                set_reveal_child: !model.running,

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 6,
                    set_margin_start: 12,
                    set_margin_end: 12,
                    set_margin_bottom: 6,
                    set_margin_top: 6,

                    gtk::Image {
                        set_icon_name: Some("network-vpn-disconnected-symbolic"),
                    },

                    gtk::Label {
                        set_halign: gtk::Align::Start,
                        set_label: &tr("Process not running. Showing the most recent logs from this session."),
                        add_css_class: "dim-label",
                    },
                },
            },

            gtk::ScrolledWindow {
                set_vexpand: true,
                #[local_ref]
                text_view -> gtk::TextView {
                    set_editable: false,
                    set_cursor_visible: false,
                    set_monospace: true,
                    set_left_margin: 12,
                    set_right_margin: 12,
                    set_top_margin: 12,
                    set_bottom_margin: 12,
                    set_wrap_mode: gtk::WrapMode::Word,
                },
            },
        }
    }

    fn init(
        logs: Self::Init,
        _root: Self::Root,
        _sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let log_buffer = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
        let text_view = gtk::TextView::builder().buffer(&log_buffer).build();

        let model = LogsPage {
            running: false,
            logs,
            log_buffer: log_buffer.clone(),
            text_view: text_view.clone(),
        };

        let text_view = &model.text_view;
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, _sender: ComponentSender<Self>) {
        match msg {
            LogsMsg::Paint => {
                let update = self.logs.take_update();
                if update.replace {
                    self.log_buffer.set_text("");
                }
                if update.lines.is_empty() {
                    return;
                }
                self.append_lines(&update.lines);
            }
            LogsMsg::QualAppendBatch(lines, delivery) => {
                let count = lines.len() as u64;
                if !lines.is_empty() {
                    self.append_lines(&lines);
                }
                delivery.stats().record_logs(count);
                delivery.consume();
            }
            LogsMsg::Clear => {
                self.logs.clear();
                self.log_buffer.set_text("");
            }
            LogsMsg::SetRunning(running) => {
                self.running = running;
            }
        }
    }
}

impl LogsPage {
    fn append_lines(&self, lines: &[String]) {
        let text = lines.join("\n");
        let mut end_iter = self.log_buffer.end_iter();
        if self.log_buffer.char_count() > 0 {
            self.log_buffer.insert(&mut end_iter, "\n");
            end_iter = self.log_buffer.end_iter();
        }
        self.log_buffer.insert(&mut end_iter, &text);

        let line_count = self.log_buffer.line_count();
        if line_count > MAX_LOG_LINES as i32 {
            let excess = line_count - MAX_LOG_LINES as i32;
            let mut start = self.log_buffer.start_iter();
            if let Some(mut trim_to) = self.log_buffer.iter_at_line(excess) {
                self.log_buffer.delete(&mut start, &mut trim_to);
            }
        }

        if let Some(mark) = self.log_buffer.mark("insert") {
            let end = self.log_buffer.end_iter();
            self.log_buffer.move_mark(&mark, &end);
            self.text_view.scroll_to_mark(&mark, 0.0, false, 0.0, 0.0);
        }
    }
}
