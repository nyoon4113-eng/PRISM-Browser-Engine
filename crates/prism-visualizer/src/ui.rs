// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The window: a live timeline of beams on every lane, and what they mean.

use crate::model::{Job, Model, WINDOW_NS};
use crate::page::{self, Controls, Feed, Frame as PageFrame};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Ui,
    pos2, vec2,
};
use prism_core::{CoreClass, Event, Priority, Route};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

const BG: Color32 = Color32::from_rgb(0x0e, 0x10, 0x13);
const PANEL: Color32 = Color32::from_rgb(0x15, 0x18, 0x1d);
const ROW: Color32 = Color32::from_rgb(0x12, 0x14, 0x18);
const GRID: Color32 = Color32::from_rgb(0x25, 0x29, 0x31);
const TEXT: Color32 = Color32::from_rgb(0xd6, 0xda, 0xe1);
const DIM: Color32 = Color32::from_rgb(0x7d, 0x85, 0x91);
/// A beam whose handler panicked.
const FAILED: Color32 = Color32::from_rgb(0xff, 0x4d, 0x5e);
/// One colour per queue, from hot to cool, like light through a prism.
const QUEUE: [Color32; 4] = [
    Color32::from_rgb(0xff, 0x7a, 0x45),
    Color32::from_rgb(0xf2, 0xc1, 0x4e),
    Color32::from_rgb(0x4c, 0xc9, 0xa0),
    Color32::from_rgb(0x7c, 0x8c, 0xff),
];
const LABEL_W: f32 = 118.0;
const AXIS_H: f32 = 22.0;
/// How long each frame stays on screen before the next one replaces it.
const HOLD: Duration = Duration::from_millis(500);

pub struct App {
    feed: Feed,
    controls: Arc<Controls>,
    model: Model,
    load: u32,
    /// The moment the work stopped at, while paused.
    frozen: Option<u64>,
    /// The frame on screen, its beams, and when it was picked.
    shown: PageFrame,
    beams: Vec<Event>,
    picked: Instant,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = PANEL;
        visuals.window_fill = PANEL;
        visuals.extreme_bg_color = BG;
        visuals.override_text_color = Some(TEXT);
        cc.egui_ctx.set_visuals(visuals);
        let controls = Arc::new(Controls {
            load: AtomicU32::new(100),
            paused: AtomicBool::new(false),
            scroll: AtomicBool::new(false),
        });
        let (feed, model) = (page::start(controls.clone()), Model::default());
        let (shown, beams, picked) = (PageFrame::default(), Vec::new(), Instant::now());
        Self {
            feed,
            controls,
            model,
            load: 100,
            frozen: None,
            shown,
            beams,
            picked,
        }
    }

    fn lane_name(&self, lane: u16) -> String {
        let core = self.feed.lanes[usize::from(lane)];
        match core.class {
            CoreClass::Gpu => "GPU".to_string(),
            _ => format!("CPU {}", core.index),
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, now: u64) {
        let count = |class| self.feed.lanes.iter().filter(|c| c.class == class).count();
        let cores = format!(
            "{} P-cores   {} E-cores   1 GPU lane (stub)",
            count(CoreClass::Performance),
            count(CoreClass::Efficiency)
        );
        ui.horizontal_centered(|ui| {
            ui.label(RichText::new("PRISM").size(17.0).strong());
            ui.label(RichText::new("Beam Visualizer").size(15.0).color(DIM));
            ui.add_space(24.0);
            ui.label(RichText::new(cores).color(DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let paused = self.frozen.is_some();
                if ui.button(if paused { "Resume" } else { "Pause" }).clicked() {
                    self.frozen = if paused { None } else { Some(now) };
                    self.controls.paused.store(!paused, Relaxed);
                }
                let scroll = ui
                    .button("Scroll page")
                    .on_hover_text("Release the delayed, off-screen beams now");
                if scroll.clicked() {
                    self.controls.scroll.store(true, Relaxed);
                }
                ui.add_space(12.0);
                if ui
                    .add(egui::Slider::new(&mut self.load, 25..=400).suffix(" %"))
                    .changed()
                {
                    self.controls.load.store(self.load, Relaxed);
                }
                ui.label(RichText::new("Work per frame").color(DIM));
            });
        });
    }

    /// Every [`HOLD`], puts the newest finished frame on screen.
    fn pick_frame(&mut self, newest: PageFrame) {
        if self.frozen.is_none()
            && self.picked.elapsed() >= HOLD
            && newest.number != self.shown.number
        {
            self.beams = self.model.between(newest.start_ns, newest.end_ns);
            self.shown = newest;
            self.picked = Instant::now();
        }
    }

    /// One page frame: every beam, on the lane that ran it, from first to last.
    fn timeline(&self, ui: &mut Ui, now: u64) {
        let f = self.shown;
        let span = f.end_ns.saturating_sub(f.start_ns).max(1);
        let lanes = self.feed.lanes.len();
        let used = self
            .beams
            .iter()
            .map(|b| 1u64 << (b.lane % 64))
            .fold(0, |a, b| a | b)
            .count_ones();
        heading(ui, &format!("Frame {}", f.number));
        let summary = format!(
            "{} beams on {used} lanes, {:.1} ms from the first beam to the last",
            self.beams.len(),
            span as f64 / 1e6
        );
        ui.label(RichText::new(summary).color(DIM));
        ui.add_space(6.0);

        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::hover());
        let area = response.rect;
        let plot = Rect::from_min_max(
            pos2(area.left() + LABEL_W, area.top()),
            pos2(area.right(), area.bottom() - AXIS_H),
        );
        let row_h = (plot.height() / lanes as f32).min(40.0);
        let bottom = plot.top() + row_h * lanes as f32;
        let x_at =
            |t: u64| plot.left() + t.saturating_sub(f.start_ns) as f32 / span as f32 * plot.width();
        let mono = FontId::monospace;

        let busy = self.model.busy(lanes, now);
        for (i, core) in self.feed.lanes.iter().enumerate() {
            let row = Rect::from_min_size(
                pos2(area.left(), plot.top() + i as f32 * row_h),
                vec2(area.width(), row_h),
            );
            if i.is_multiple_of(2) {
                painter.rect_filled(row, 0.0, ROW);
            }
            let y = row.center().y;
            painter.text(
                pos2(area.left() + 6.0, y),
                Align2::LEFT_CENTER,
                self.lane_name(i as u16),
                mono(12.0),
                TEXT,
            );
            painter.text(
                pos2(area.left() + 62.0, y),
                Align2::LEFT_CENTER,
                core.class.name(),
                mono(11.0),
                DIM,
            );
            let pct = format!("{:.0}%", busy[i] * 100.0);
            painter.text(
                pos2(plot.left() - 10.0, y),
                Align2::RIGHT_CENTER,
                pct,
                mono(11.0),
                DIM,
            );
        }
        // A tick every 1, 2 or 5 units, as few as keep eight or fewer on screen.
        let ms = span as f32 / 1e6;
        let step = [0.1_f32, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0]
            .into_iter()
            .find(|s| ms / s <= 8.0)
            .unwrap_or(100.0);
        for tick in 0..=(ms / step) as u32 {
            let x = plot.left() + tick as f32 * step / ms * plot.width();
            painter.line_segment(
                [pos2(x, plot.top()), pos2(x, bottom)],
                Stroke::new(1.0_f32, GRID),
            );
            let label = format!("{:.1} ms", tick as f32 * step);
            painter.text(
                pos2(x, bottom + 6.0),
                Align2::CENTER_TOP,
                label,
                mono(10.0),
                DIM,
            );
        }

        let mut hovered = None;
        for b in &self.beams {
            let top = plot.top() + f32::from(b.lane) * row_h;
            let x0 = x_at(b.start_ns);
            let x1 = x_at(b.start_ns + b.dur_ns).max(x0 + 1.0);
            let r = Rect::from_min_max(pos2(x0, top + 3.0), pos2(x1, top + row_h - 3.0));
            let fill = if b.failed {
                FAILED
            } else {
                QUEUE[b.priority as usize]
            };
            painter.rect_filled(r, 1.0, fill);
            if b.stolen {
                painter.rect_filled(
                    Rect::from_min_max(r.left_top(), pos2(r.right(), r.top() + 2.0)),
                    0.0,
                    TEXT,
                );
            }
            if response
                .hover_pos()
                .is_some_and(|p| r.expand(1.0).contains(p))
            {
                hovered = Some(*b);
            }
        }
        if let Some(b) = hovered {
            let _ = response.on_hover_ui_at_pointer(|ui| self.beam_tip(ui, &b));
        }
    }

    fn beam_tip(&self, ui: &mut Ui, b: &Event) {
        let kind = self.feed.kinds[usize::from(b.kind)];
        ui.label(RichText::new(format!("{kind}  ·  {} items", b.items)).strong());
        ui.label(format!(
            "{} queue, {} route, on {}",
            b.priority.name(),
            b.route.name(),
            self.lane_name(b.lane)
        ));
        ui.label(format!("ran for {:.0} µs", b.dur_ns as f64 / 1e3));
        let part = match b.route {
            Route::Merge => format!("{} tiny jobs merged into this beam", b.parts),
            _ => format!("one of {} beams from job {}", b.parts, b.job),
        };
        ui.label(RichText::new(part).color(DIM));
        if b.stolen {
            ui.label(RichText::new("stolen from a busier lane").color(DIM));
        }
        if b.failed {
            ui.label(RichText::new("crashed: its handler panicked").color(FAILED));
        }
    }

    fn side(&self, ui: &mut Ui) {
        heading(ui, "Queues");
        for p in Priority::ALL {
            let recent = self.model.beams.iter().filter(|b| b.priority == p).count();
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().rect_filled(r, 2.0, QUEUE[p as usize]);
                ui.label(p.name());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let per_s = recent as f64 * 1e9 / WINDOW_NS as f64;
                    ui.label(
                        RichText::new(format!("{per_s:.0} beams/s"))
                            .monospace()
                            .color(DIM),
                    );
                });
            });
        }
        ui.add_space(4.0);
        ui.label(RichText::new("A light top edge marks a stolen beam. The % by each lane is how busy it was over the last 2 s.").small().color(DIM));

        heading(ui, "Routes");
        let most = self.model.routes.iter().copied().max().unwrap_or(0).max(1);
        for route in Route::ALL {
            let n = self.model.routes[route as usize];
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
            let fill = Rect::from_min_size(
                r.left_top(),
                vec2(r.width() * n as f32 / most as f32, r.height()),
            );
            ui.painter().rect_filled(r, 2.0, GRID);
            ui.painter()
                .rect_filled(fill, 2.0, Color32::from_rgb(0x3a, 0x41, 0x4c));
            ui.painter().text(
                r.left_center() + vec2(8.0, 0.0),
                Align2::LEFT_CENTER,
                route.name(),
                FontId::proportional(13.0),
                TEXT,
            );
            ui.painter().text(
                r.right_center() - vec2(8.0, 0.0),
                Align2::RIGHT_CENTER,
                n.to_string(),
                FontId::monospace(12.0),
                TEXT,
            );
        }

        heading(ui, "Cost model, ns per item");
        egui::Grid::new("cost")
            .num_columns(3)
            .spacing([18.0, 3.0])
            .show(ui, |ui| {
                for h in ["kind", "guess", "learned"] {
                    ui.label(RichText::new(h).small().color(DIM));
                }
                ui.end_row();
                for (i, name) in self.feed.kinds.iter().enumerate() {
                    ui.label(*name);
                    ui.label(
                        RichText::new(format!("{:.0}", self.feed.guesses[i]))
                            .monospace()
                            .color(DIM),
                    );
                    ui.label(
                        RichText::new(format!("{:.0}", self.feed.cost.per_item(i as u16)))
                            .monospace(),
                    );
                    ui.end_row();
                }
            });
    }

    fn jobs(&self, ui: &mut Ui) {
        heading(ui, "Latest jobs");
        for job in &self.model.done {
            ui.horizontal(|ui| {
                let kind = self.feed.kinds[usize::from(job.kind)];
                ui.label(RichText::new(format!("{kind:<7}")).monospace());
                ui.label(RichText::new(describe(job)).color(DIM));
            });
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Read the frame before the events, so all of its beams have arrived.
        let newest = *self.feed.frame.lock().unwrap_or_else(|e| e.into_inner());
        for e in self.feed.events.try_iter() {
            self.model.add(e);
        }
        self.pick_frame(newest);
        let now = self
            .frozen
            .unwrap_or_else(|| self.feed.epoch.elapsed().as_nanos() as u64);
        self.model.prune(now);
        let frame = |fill| {
            Frame::default()
                .fill(fill)
                .inner_margin(Margin::symmetric(16, 10))
        };
        egui::TopBottomPanel::top("top")
            .exact_height(46.0)
            .frame(frame(PANEL))
            .show(ctx, |ui| self.top_bar(ui, now));
        egui::SidePanel::right("side")
            .exact_width(270.0)
            .resizable(false)
            .frame(frame(PANEL))
            .show(ctx, |ui| self.side(ui));
        egui::TopBottomPanel::bottom("jobs")
            .exact_height(190.0)
            .resizable(false)
            .frame(frame(PANEL))
            .show(ctx, |ui| self.jobs(ui));
        egui::CentralPanel::default()
            .frame(frame(BG))
            .show(ctx, |ui| self.timeline(ui, now));
        if self.frozen.is_none() {
            ctx.request_repaint();
        }
    }
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(8.0);
    ui.label(
        RichText::new(text.to_uppercase())
            .size(11.0)
            .strong()
            .color(DIM),
    );
    ui.add_space(2.0);
}

/// One line saying what the router did with a job.
fn describe(job: &Job) -> String {
    let ms = job.busy_ns as f64 / 1e6;
    match job.route {
        Route::Skip => format!("{} items skipped: the result is already known", job.items),
        Route::Delay => format!(
            "{} items delayed until the page scrolls near them",
            job.items
        ),
        Route::Merge => format!("{} tiny jobs merged into one beam, {ms:.2} ms", job.parts),
        Route::Cpu | Route::Gpu => format!(
            "{} items split into {} beams on {} lanes, {} stolen, {ms:.1} ms of work",
            job.items,
            job.parts,
            job.lane_count(),
            job.stolen
        ),
    }
}
