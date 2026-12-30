use std::sync::Arc;

use adw::prelude::*;
use relm4::adw;
use relm4::prelude::*;
use v2ray_rs_core::models::ConnectionNodeRef;

use crate::desktop::bridge::DaemonBridge;

const DIALOG_WIDTH: i32 = 700;
const DIALOG_HEIGHT: i32 = 500;
const LOADING_NOTICE: &str = "Loading generated config...";

pub struct ConfigPreviewDialog {
    bridge: Arc<DaemonBridge>,
    node_ref: ConnectionNodeRef,
    text_buffer: gtk::TextBuffer,
    text_view: gtk::TextView,
    content: Option<String>,
    status: Option<String>,
    load_generation: u64,
}

#[derive(Debug)]
pub enum ConfigPreviewInput {
    Refresh,
    SetTarget(ConnectionNodeRef),
    Loaded {
        generation: u64,
        result: Result<String, String>,
    },
}

#[derive(Debug)]
pub enum ConfigPreviewCommandOutput {
    PreviewLoaded {
        generation: u64,
        result: Result<String, String>,
    },
}

async fn load_preview(
    bridge: Arc<DaemonBridge>,
    node_ref: ConnectionNodeRef,
    generation: u64,
) -> ConfigPreviewCommandOutput {
    let result = bridge
        .config_preview(node_ref)
        .await
        .map(|preview| preview.config)
        .map_err(|err| err.to_string());
    ConfigPreviewCommandOutput::PreviewLoaded { generation, result }
}

#[relm4::component(pub)]
impl Component for ConfigPreviewDialog {
    type Init = (Arc<DaemonBridge>, ConnectionNodeRef);
    type Input = ConfigPreviewInput;
    type Output = ();
    type CommandOutput = ConfigPreviewCommandOutput;

    view! {
        adw::Dialog {
            set_title: "Generated Config",
            set_content_width: DIALOG_WIDTH,
            set_content_height: DIALOG_HEIGHT,
            #[wrap(Some)]
            set_child = &gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 12,
                set_margin_top: 12,
                set_margin_bottom: 12,
                set_margin_start: 12,
                set_margin_end: 12,

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 6,

                    gtk::Button {
                        set_label: "Refresh",
                        connect_clicked[sender] => move |_| {
                            sender.input(ConfigPreviewInput::Refresh);
                        },
                    },
                },

                gtk::ScrolledWindow {
                    set_vexpand: true,
                    #[watch]
                    set_visible: model.status.is_none(),

                    #[local_ref]
                    text_view -> gtk::TextView {
                        set_editable: false,
                        set_cursor_visible: false,
                        set_monospace: true,
                        set_wrap_mode: gtk::WrapMode::None,
                        set_left_margin: 12,
                        set_right_margin: 12,
                        set_top_margin: 12,
                        set_bottom_margin: 12,
                    },
                },

                adw::StatusPage {
                    set_icon_name: Some("document-open-symbolic"),
                    set_title: "Generated config unavailable",
                    #[watch]
                    set_description: model.status.as_deref(),
                    #[watch]
                    set_visible: model.status.is_some(),
                    set_vexpand: true,
                },
            },
        }
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let (bridge, node_ref) = init;
        let text_buffer = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
        let text_view = gtk::TextView::builder().buffer(&text_buffer).build();

        let model = ConfigPreviewDialog {
            bridge,
            node_ref,
            text_buffer,
            text_view,
            content: None,
            status: None,
            load_generation: 0,
        };
        let generation = model.load_generation;
        let bridge = model.bridge.clone();
        let node_ref = model.node_ref;
        sender.oneshot_command(load_preview(bridge, node_ref, generation));
        model.update_text();

        let text_view = &model.text_view;
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match msg {
            ConfigPreviewInput::Refresh => {
                self.status = None;
                self.update_text();
                self.load_generation = self.load_generation.wrapping_add(1);
                let generation = self.load_generation;
                let bridge = self.bridge.clone();
                let node_ref = self.node_ref;
                sender.oneshot_command(load_preview(bridge, node_ref, generation));
            }
            ConfigPreviewInput::SetTarget(node_ref) => {
                self.node_ref = node_ref;
                self.content = None;
                self.status = None;
                self.load_generation = self.load_generation.wrapping_add(1);
                let generation = self.load_generation;
                let bridge = self.bridge.clone();
                let node_ref = self.node_ref;
                self.update_text();
                sender.oneshot_command(load_preview(bridge, node_ref, generation));
            }
            ConfigPreviewInput::Loaded { generation, result } => {
                if generation != self.load_generation {
                    return;
                }
                match result {
                    Ok(config) => {
                        self.status = None;
                        self.content = Some(config);
                    }
                    Err(err) => {
                        self.status = Some(format!("Failed to load generated config: {err}"));
                        self.content = None;
                    }
                }
                self.update_text();
            }
        }
    }

    fn update_cmd(
        &mut self,
        msg: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match msg {
            ConfigPreviewCommandOutput::PreviewLoaded { generation, result } => {
                sender.input(ConfigPreviewInput::Loaded { generation, result });
            }
        }
    }
}

impl ConfigPreviewDialog {
    fn update_text(&self) {
        let text = self
            .status
            .as_deref()
            .or(self.content.as_deref())
            .unwrap_or(LOADING_NOTICE);
        self.text_buffer.set_text(text);
    }
}
