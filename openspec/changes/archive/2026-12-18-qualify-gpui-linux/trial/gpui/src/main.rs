use gpui::{
    App, Bounds, ClickEvent, Context, FocusHandle, KeyDownEvent, ScrollStrategy, TitlebarOptions,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions, canvas, div, prelude::*, px, rgb,
    size, uniform_list,
};
use renderer_trial::trace::{self, Action, CAPACITY, INTERVAL, NODES, SOURCES, STEPS, Tick};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ops::Range,
    process::ExitCode,
    rc::Rc,
    time::{Duration, Instant},
};

const LAST_LOG: &str = "line-11999";
const LAST_LABEL: &str = "edit-5925";
const SCROLL_NODE: usize = 50;

#[derive(Default)]
struct Rendered {
    first_source: Option<String>,
    scroll_target: bool,
    status: Option<&'static str>,
    draft: Option<String>,
    log_tail: bool,
}

struct Trial {
    labels: Vec<String>,
    latencies: Vec<Option<u64>>,
    expanded: [bool; SOURCES],
    logs: VecDeque<String>,
    draft: Option<String>,
    pending: bool,
    rows_scroll: UniformListScrollHandle,
    logs_scroll: UniformListScrollHandle,
    focus: FocusHandle,
    actions: [usize; 5],
    rendered_actions: [usize; 5],
    ticks: usize,
    rendered: Rc<RefCell<Rendered>>,
}

impl Trial {
    fn new(cx: &App) -> Self {
        Self {
            labels: (0..SOURCES).map(|i| format!("Source {}", i % 10)).collect(),
            latencies: vec![None; SOURCES * NODES],
            expanded: [false; SOURCES],
            logs: VecDeque::with_capacity(CAPACITY),
            draft: None,
            pending: true,
            rows_scroll: UniformListScrollHandle::new(),
            logs_scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            actions: [0; 5],
            rendered_actions: [0; 5],
            ticks: 0,
            rendered: Rc::default(),
        }
    }

    fn perform(&mut self, action: Action) {
        self.actions[action as usize] += 1;
        match action {
            Action::Expand => {
                self.expanded[0] = !self.expanded[0];
                self.rows_scroll
                    .scroll_to_item_strict(0, ScrollStrategy::Top);
            }
            Action::Scroll => {
                let row = if self.expanded[0] { SCROLL_NODE + 1 } else { 0 };
                self.rows_scroll
                    .scroll_to_item_strict(row, ScrollStrategy::Top);
            }
            Action::Edit => self.draft = Some(self.labels[0].clone()),
            Action::Cancel => self.pending = false,
            Action::Retry => self.pending = true,
        }
    }

    fn save_label(&mut self) {
        if let Some(label) = self.draft.take().filter(|label| !label.trim().is_empty()) {
            self.labels[0] = label;
        }
    }

    fn paint_probe(&self, observe: impl FnOnce(&mut Rendered) + 'static) -> impl IntoElement {
        let rendered = Rc::clone(&self.rendered);
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                if bounds.intersects(&window.content_mask().bounds) {
                    observe(&mut rendered.borrow_mut());
                }
            },
        )
        .absolute()
        .inset_0()
    }

    fn check_action_frame(&mut self, step: usize, action: Action) {
        let frame = self.rendered.borrow();
        let source = if self.expanded[0] { "−" } else { "+" };
        let source = format!("{source} {}", self.labels[0]);
        let seen = match action {
            Action::Expand => frame.first_source.as_ref() == Some(&source),
            Action::Scroll if self.expanded[0] => frame.scroll_target,
            Action::Scroll => frame.first_source.as_ref() == Some(&source),
            Action::Edit => frame.draft.as_deref() == Some(&format!("edit-{step}▏")),
            Action::Cancel => frame.status == Some("Probe canceled") && frame.draft.is_none(),
            Action::Retry => frame.status == Some("Probe pending") && frame.draft.is_none(),
        };
        if seen {
            self.rendered_actions[action as usize] += 1;
        } else {
            eprintln!(
                "GPUI replay action {action:?} at tick {step} was absent from rendered frames"
            );
        }
    }

    fn replay_tick(&mut self, tick: Tick) {
        self.ticks += 1;
        self.latencies[tick.source * NODES + tick.node] = Some(tick.latency_ms);
        for line in tick.lines {
            if self.logs.len() == CAPACITY {
                self.logs.pop_front();
            }
            self.logs.push_back(line);
        }
        self.logs_scroll
            .scroll_to_item(self.logs.len() - 1, ScrollStrategy::Bottom);
        if let Some(action) = tick.action {
            if action == Action::Cancel {
                self.save_label();
            }
            self.perform(action);
            if action == Action::Edit {
                self.draft = Some(format!("edit-{}", tick.step));
            }
        }
    }

    fn print_result(&self) -> bool {
        let probes = self.latencies.iter().flatten().count();
        let sum: u64 = self.latencies.iter().flatten().sum();
        let first = self.logs.front().map(String::as_str);
        let last = self.logs.back().map(String::as_str);
        let label = &self.labels[0];
        let frame = self.rendered.borrow();
        let visible_label = frame.first_source.as_deref() == Some("+ edit-5925");
        let visible_tail = frame.log_tail && self.logs_scroll.is_scrolled_to_end() == Some(true);
        if !visible_label || !visible_tail {
            eprintln!(
                "GPUI replay final frame missing expected content (label={visible_label}, tail={visible_tail})"
            );
        }
        println!(
            "RENDERED actions={:?} label={visible_label} tail={visible_tail}",
            self.rendered_actions
        );
        let expected = trace::ticks().all(|tick| {
            self.latencies[tick.source * NODES + tick.node] == Some(tick.latency_ms)
                && tick.lines.iter().enumerate().all(|(index, line)| {
                    (tick.step * 2 + index)
                        .checked_sub(STEPS * 2 - CAPACITY)
                        .is_none_or(|offset| self.logs.get(offset) == Some(line))
                })
        });
        println!(
            "RESULT ticks={} probes={probes} latency_sum={sum} logs={} first={} last={} label={label} actions={:?} pending={} expanded={}",
            self.ticks,
            self.logs.len(),
            first.unwrap_or("-"),
            last.unwrap_or("-"),
            self.actions,
            self.pending,
            self.expanded[0],
        );
        expected
            && self.ticks == STEPS
            && self.actions == [48; 5]
            && probes == STEPS
            && self.logs.len() == CAPACITY
            && label == LAST_LABEL
            && self.pending
            && !self.expanded[0]
            && self.draft.is_none()
            && self.rendered_actions == self.actions
            && visible_label
            && visible_tail
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if let Some(draft) = &mut self.draft {
            match key.key.as_str() {
                "escape" => self.draft = None,
                "enter" => self.save_label(),
                "backspace" => {
                    draft.pop();
                }
                _ => {
                    if let Some(text) = &key.key_char {
                        draft.push_str(text);
                    }
                }
            }
        } else {
            match key.key.as_str() {
                "space" | "enter" => self.perform(Action::Expand),
                "e" => self.perform(Action::Edit),
                _ => return,
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let mut logical_row = 0;
        let mut visible = Vec::with_capacity(range.len());
        for (source, label) in self.labels.iter().enumerate() {
            if logical_row >= range.end {
                break;
            }
            let expanded = self.expanded[source];
            if range.contains(&logical_row) {
                let text = format!("{} {label}", if expanded { "−" } else { "+" });
                let mut row = div().relative().child(text.clone());
                if source == 0 {
                    row = row.child(self.paint_probe(|frame| frame.first_source = Some(text)));
                }
                visible.push(
                    row.id(source)
                        .h(px(26.0))
                        .px_3()
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(0x303a49)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.expanded[source] = !this.expanded[source];
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            logical_row += 1;
            if expanded {
                let start = range.start.saturating_sub(logical_row).min(NODES);
                let end = range.end.saturating_sub(logical_row).min(NODES);
                for node in start..end {
                    let delay = self.latencies[source * NODES + node]
                        .map_or_else(|| "—".to_string(), |ms| format!("{ms} ms"));
                    let mut row = div()
                        .relative()
                        .h(px(26.0))
                        .pl_6()
                        .child(format!("Node {}    {delay}", node % 10));
                    if source == 0 && node == SCROLL_NODE {
                        row = row.child(self.paint_probe(|frame| frame.scroll_target = true));
                    }
                    visible.push(row.into_any_element());
                }
                logical_row += NODES;
            }
        }
        visible
    }
}

fn button(
    id: &'static str,
    label: &'static str,
    clicked: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_sm()
        .bg(rgb(0x344256))
        .hover(|style| style.bg(rgb(0x526984)))
        .cursor_pointer()
        .on_click(clicked)
        .child(label)
}

impl Render for Trial {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = SOURCES + self.expanded.iter().filter(|expanded| **expanded).count() * NODES;
        let status = if self.pending {
            "Probe pending"
        } else {
            "Probe canceled"
        };
        let mut root = div()
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(0x181d26))
            .text_color(rgb(0xe4e9f1))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .p_3()
                    .items_center()
                    .child(
                        div()
                            .relative()
                            .child(status)
                            .child(self.paint_probe(move |frame| frame.status = Some(status))),
                    )
                    .child(button(
                        "edit",
                        "Edit first source",
                        cx.listener(|this, _, _, cx| {
                            this.perform(Action::Edit);
                            cx.notify();
                        }),
                    ))
                    .child(button(
                        "cancel",
                        "Cancel probe",
                        cx.listener(|this, _, _, cx| {
                            this.perform(Action::Cancel);
                            cx.notify();
                        }),
                    ))
                    .child(button(
                        "retry",
                        "Retry",
                        cx.listener(|this, _, _, cx| {
                            this.perform(Action::Retry);
                            cx.notify();
                        }),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_1()
                    .child(
                        div().w_1_2().h_full().bg(rgb(0x222936)).child(
                            uniform_list("sources", rows, cx.processor(Self::rows))
                                .track_scroll(&self.rows_scroll)
                                .size_full(),
                        ),
                    )
                    .child(
                        div().w_1_2().h_full().bg(rgb(0x10141b)).child(
                            uniform_list(
                                "logs",
                                self.logs.len(),
                                cx.processor(|this, range: Range<usize>, _, _| {
                                    range
                                        .map(|index| {
                                            let line = &this.logs[index];
                                            let row = div()
                                                .relative()
                                                .h(px(24.0))
                                                .px_3()
                                                .child(line.clone());
                                            if line == LAST_LOG {
                                                row.child(
                                                    this.paint_probe(|frame| frame.log_tail = true),
                                                )
                                            } else {
                                                row
                                            }
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .track_scroll(&self.logs_scroll)
                            .size_full(),
                        ),
                    ),
            );
        if let Some(draft) = &self.draft {
            let text = format!("{draft}▏");
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(0x10141b).opacity(0.92))
                    .child(
                        div()
                            .w(px(370.0))
                            .p_4()
                            .rounded_sm()
                            .bg(rgb(0x222936))
                            .child("Source name")
                            .child(
                                div()
                                    .relative()
                                    .my_3()
                                    .p_2()
                                    .border_1()
                                    .border_color(rgb(0x526984))
                                    .child(text.clone())
                                    .child(self.paint_probe(|frame| frame.draft = Some(text))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(button(
                                        "save-edit",
                                        "Save",
                                        cx.listener(|this, _, _, cx| {
                                            this.save_label();
                                            cx.notify();
                                        }),
                                    ))
                                    .child(button(
                                        "cancel-edit",
                                        "Cancel",
                                        cx.listener(|this, _, _, cx| {
                                            this.draft = None;
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    ),
            );
        }
        root
    }
}

fn run_replay(window: &mut Window, cx: &mut Context<Trial>, exit_ok: Rc<Cell<bool>>) {
    let executor = cx.background_executor().clone();
    cx.spawn_in(window, async move |view, cx| {
        let start = Instant::now();
        let mut previous_action = None;
        for tick in trace::ticks() {
            let at = start + INTERVAL * tick.step as u32;
            executor
                .timer(at.saturating_duration_since(Instant::now()))
                .await;
            if view
                .update(cx, |trial, cx| {
                    if let Some(action) = tick.action {
                        if let Some((step, action)) = previous_action.replace((tick.step, action)) {
                            trial.check_action_frame(step, action);
                        }
                        *trial.rendered.borrow_mut() = Rendered::default();
                    }
                    trial.replay_tick(tick);
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
        }
        let capture_timer = executor.clone();
        let _ = view.update_in(cx, |_, window, cx| {
            cx.on_next_frame(window, move |_, window, cx| {
                cx.on_next_frame(window, move |trial, window, cx| {
                    if let Some((step, action)) = previous_action {
                        trial.check_action_frame(step, action);
                    }
                    if !trial.print_result() {
                        cx.quit();
                        return;
                    }
                    cx.spawn_in(window, async move |_, cx| {
                        capture_timer.timer(Duration::from_secs(2)).await;
                        let _ = cx.update(|_, cx| {
                            exit_ok.set(true);
                            cx.quit();
                        });
                    })
                    .detach();
                });
            });
        });
    })
    .detach();
}

fn main() -> ExitCode {
    let replay = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        [flag] if flag == "--replay" => true,
        _ => {
            eprintln!("Usage: renderer-trial [--replay]");
            return ExitCode::FAILURE;
        }
    };
    if std::env::var_os("GPUI_HEADLESS").is_some()
        || !["WAYLAND_DISPLAY", "DISPLAY"]
            .into_iter()
            .any(|name| std::env::var_os(name).is_some_and(|display| !display.is_empty()))
    {
        eprintln!("GPUI trial requires a reachable Wayland or X11 display");
        return ExitCode::FAILURE;
    }
    let ready = Rc::new(Cell::new(false));
    let exit_ok = Rc::clone(&ready);
    gpui_platform::application().run(move |cx| {
        let backend = cx.compositor_name();
        if backend == "headless" {
            eprintln!("GPUI trial requires a reachable Wayland or X11 display");
            cx.quit();
            return;
        }
        let frame_seen = Rc::new(Cell::new(false));
        let watchdog_ready = Rc::clone(&frame_seen);
        let timer = cx.background_executor().timer(Duration::from_secs(10));
        cx.spawn(async move |cx| {
            timer.await;
            if !watchdog_ready.get() {
                eprintln!("No rendered window on {backend} within 10 seconds");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        if replay {
            let timer = cx.background_executor().timer(Duration::from_secs(80));
            cx.spawn(async move |cx| {
                timer.await;
                eprintln!("GPUI trial did not complete within 80 seconds");
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
        let bounds = Bounds::centered(None, size(px(1000.0), px(720.0)), cx);
        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("GPUI renderer trial".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                let view = cx.new(|cx| Trial::new(cx));
                view.read(cx).focus.clone().focus(window, cx);
                let startup_view = view.downgrade();
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |window, cx| {
                        let Some(gpu) = window.gpu_specs() else {
                            eprintln!("GPUI trial requires a working GPU adapter on {backend}");
                            cx.quit();
                            return;
                        };
                        println!(
                            "FRAME backend={backend} scale={} gpu={gpu:?}",
                            window.scale_factor()
                        );
                        frame_seen.set(true);
                        if replay {
                            if let Some(view) = startup_view.upgrade() {
                                view.update(cx, |_, cx| run_replay(window, cx, exit_ok));
                            } else {
                                cx.quit();
                            }
                        } else {
                            exit_ok.set(true);
                        }
                    });
                });
                view
            },
        );
        cx.spawn(async move |cx| {
            let result = result.await;
            cx.update(|cx| match result {
                Ok(_) => cx.activate(true),
                Err(error) => {
                    eprintln!("Cannot open the GPUI trial on {backend}: {error:#}");
                    cx.quit();
                }
            });
        })
        .detach();
    });
    if ready.get() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
