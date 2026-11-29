//! The window. Draws [`View`] and sends [`Command`]s; holds only what is purely on screen.

use std::sync::{Arc, Mutex};

use eframe::egui;
use innertube::SongItem;
use player::Player;
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedSender;

use crate::controller::{self, Command, View};
use crate::engine::Engine;

pub struct App {
    commands: UnboundedSender<Command>,
    view: Arc<Mutex<View>>,
    query: String,
    /// Where the seek bar is being dragged to.
    scrub: Option<f64>,
}

impl App {
    pub fn new(runtime: Handle, ctx: egui::Context) -> Result<Self, String> {
        // mpv's seek cache lives here, apart from the Tauri app's data.
        let cache = std::env::temp_dir().join("limusic-native-cache");
        std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
        let player = Player::new(&cache.to_string_lossy()).map_err(|e| e.to_string())?;
        let (commands, view) = controller::start(runtime, Engine::new()?, player, ctx)?;
        Ok(Self { commands, view, query: String::new(), scrub: None })
    }

    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    fn search_bar(&mut self, ui: &mut egui::Ui, view: &View) {
        ui.horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Search songs")
                    .desired_width(360.0),
            );
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let clicked = ui.button("Search").clicked();
            let query = self.query.trim();
            if (entered || clicked) && !query.is_empty() {
                self.send(Command::Search(query.to_owned()));
            }
            if view.searching {
                ui.spinner();
            }
        });
        if let Some(error) = &view.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }

    fn player_bar(&mut self, ui: &mut egui::Ui, view: &View) {
        let now = view.current.and_then(|i| view.queue.get(i));
        ui.add(egui::Label::new(now.map_or("Nothing playing".to_owned(), describe)).truncate());
        ui.horizontal(|ui| {
            if ui.button("Prev").clicked() {
                self.send(Command::Prev);
            }
            let label = if view.playing { "Pause" } else { "Play" };
            if ui.add_enabled(!view.queue.is_empty(), egui::Button::new(label)).clicked() {
                self.send(Command::Toggle);
            }
            if ui.button("Next").clicked() {
                self.send(Command::Next);
            }
            if view.loading {
                ui.spinner();
            }
            let mut volume = view.volume;
            if ui.add(egui::Slider::new(&mut volume, 0..=100).text("Volume")).changed() {
                self.send(Command::Volume(volume));
            }
        });
        ui.horizontal(|ui| {
            let mut at = self.scrub.unwrap_or(view.position);
            ui.label(clock(at));
            ui.spacing_mut().slider_width = (ui.available_width() - 64.0).max(80.0);
            let bar = ui.add_enabled(
                view.duration > 0.0,
                egui::Slider::new(&mut at, 0.0..=view.duration.max(1.0)).show_value(false),
            );
            // Seek once, on release, not for every pixel of a drag.
            if bar.drag_stopped() {
                self.scrub = None;
                self.send(Command::Seek(at));
            } else if bar.dragged() {
                self.scrub = Some(at);
            } else if bar.changed() {
                self.send(Command::Seek(at));
            }
            ui.label(clock(view.duration));
        });
    }

    fn queue_list(&mut self, ui: &mut egui::Ui, view: &View) {
        ui.heading("Queue");
        let height = ui.spacing().interact_size.y;
        // Only the rows in view are laid out, however long the list is.
        egui::ScrollArea::vertical().id_salt("queue").auto_shrink([false, false]).show_rows(
            ui,
            height,
            view.queue.len(),
            |ui, rows| {
                for i in rows {
                    ui.horizontal(|ui| {
                        if ui.button("Remove").clicked() {
                            self.send(Command::Remove(i));
                        }
                        let row = egui::SelectableLabel::new(
                            view.current == Some(i),
                            view.queue[i].title.as_str(),
                        );
                        if ui.add(row).clicked() {
                            self.send(Command::Jump(i));
                        }
                    });
                }
            },
        );
    }

    fn results_list(&mut self, ui: &mut egui::Ui, view: &View) {
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().id_salt("results").auto_shrink([false, false]).show_rows(
            ui,
            height,
            view.results.len(),
            |ui, rows| {
                for i in rows {
                    ui.horizontal(|ui| {
                        if ui.button("Play").clicked() {
                            self.send(Command::PlayResult(i));
                        }
                        if ui.button("Queue").clicked() {
                            self.send(Command::Enqueue(i));
                        }
                        ui.add(egui::Label::new(describe(&view.results[i])).truncate());
                    });
                }
            },
        );
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let view = self.view.lock().unwrap().clone();
        // Space plays and pauses, unless a widget has the keyboard.
        if ctx.memory(|m| m.focused()).is_none() && ctx.input(|i| i.key_pressed(egui::Key::Space)) {
            self.send(Command::Toggle);
        }
        egui::TopBottomPanel::top("search").show(ctx, |ui| self.search_bar(ui, &view));
        egui::TopBottomPanel::bottom("player").show(ctx, |ui| self.player_bar(ui, &view));
        egui::SidePanel::right("queue_panel")
            .default_width(300.0)
            .show(ctx, |ui| self.queue_list(ui, &view));
        egui::CentralPanel::default().show(ctx, |ui| self.results_list(ui, &view));
    }
}

fn describe(song: &SongItem) -> String {
    let mut line = format!("{} - {}", song.title, song.artists);
    if let Some(d) = &song.duration {
        line.push_str(&format!("  ({d})"));
    }
    line
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}
