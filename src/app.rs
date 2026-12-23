//! The window.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use anyhow::{Result, anyhow};
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align, Align2, CentralPanel, Color32, CornerRadius, FontFamily, FontId, Frame, Key,
    Label, Layout, Margin, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui,
    UiBuilder, ViewportCommand, WidgetInfo, pos2, vec2,
};

pub use crate::analysis::Source;
use crate::analysis::{self, Analysis, Song};
use crate::audio::{EXTENSIONS, MAX_SECONDS};
use crate::key::KeyResult;
use crate::look::{self, BODY, Icon, Kind, SMALL, TEXT, bold, display, line, music};
use crate::player::{Player, Sound, Status};
use crate::progress::Progress;
use crate::rhythm::{Meter, Signature, Tempo};
use crate::youtube::{self, Download};

/// Size of the three answers.
const ANSWER: f32 = 58.0;
/// Just fits a result without scrolling.
const SMALLEST: [f32; 2] = [580.0, 640.0];
/// The strip along the top that holds the window's own buttons.
const TOOLBAR: f32 = 46.0;
/// Content stays readable in a wide window.
const CONTENT_WIDTH: f32 = 720.0;
/// Below these, a result is shown as uncertain.
const SURE_AGREEMENT: f32 = 0.6;
const SURE_KEY: f32 = 0.6;

const SHOW_SAVED: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show in folder"
};

pub fn run(initial: Option<Source>) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Downbeat")
            .with_icon(icon())
            .with_inner_size([800.0, 680.0])
            .with_min_inner_size(SMALLEST)
            // On a Mac the page runs to the top of the window, behind its buttons.
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
        ..Default::default()
    };
    eframe::run_native(
        "Downbeat",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, initial)))),
    )
    .map_err(|e| anyhow!("Couldn't open the window: {e}"))
}

/// The icon to use while the app runs. Without one, egui shows its own.
fn icon() -> egui::IconData {
    if cfg!(target_os = "macos") {
        // Empty means the one in the app bundle, which has all sizes.
        return egui::IconData::default();
    }
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default()
}

pub struct App {
    link: String,
    /// Why the text in the link field wasn't accepted.
    link_error: Option<&'static str>,
    /// Puts the cursor in the link field at the next frame.
    focus_link: bool,
    /// None is the start page.
    song: Option<Entry>,
    player: Player,
}

struct Entry {
    source: Source,
    state: State,
}

enum State {
    Working(Job),
    Done(Box<Finished>),
    Failed(String),
}

struct Job {
    progress: Arc<Progress>,
    outcome: Receiver<Result<Song>>,
}

/// Cancelling, or moving on to another song, stops the work.
impl Drop for Job {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

struct Finished {
    song: Song,
    /// Where the audio was last saved, or why it couldn't be.
    saved: Option<Result<PathBuf, String>>,
}

impl App {
    /// Starts with `initial` already being analysed, if given.
    pub fn new(ctx: &egui::Context, initial: Option<Source>) -> Self {
        look::apply(ctx);
        let mut app = Self {
            link: String::new(),
            link_error: None,
            focus_link: true,
            song: None,
            player: Player::default(),
        };
        if let Some(source) = initial {
            app.start(source, ctx);
        }
        app
    }

    /// Analyses `source` in place of the song there is.
    fn start(&mut self, source: Source, ctx: &egui::Context) {
        self.link_error = None;
        self.player.unload();
        let progress = Arc::new(Progress::default());
        let (sender, outcome) = mpsc::channel();
        let job = Job {
            progress: progress.clone(),
            outcome,
        };
        self.song = Some(Entry {
            source: source.clone(),
            state: State::Working(job),
        });
        let ctx = ctx.clone();
        thread::spawn(move || {
            // The receiver is gone if the user cancelled.
            let _ = sender.send(analysis::analyze_source(&source, &progress));
            ctx.request_repaint();
        });
    }

    fn start_link(&mut self, ctx: &egui::Context) {
        match youtube::parse_url(&self.link) {
            Some(url) => {
                self.link.clear();
                self.start(Source::YouTube(url), ctx);
            }
            None => self.link_error = Some("That isn't a link to a YouTube video."),
        }
    }

    fn cancel(&mut self) {
        self.song = None;
        self.link_error = None;
        self.focus_link = true;
    }

    fn collect_result(&mut self) {
        let Some(song) = &mut self.song else {
            return;
        };
        let State::Working(job) = &song.state else {
            return;
        };
        song.state = match job.outcome.try_recv() {
            Ok(Ok(song)) => State::Done(Box::new(Finished { song, saved: None })),
            Ok(Err(e)) => State::Failed(e.to_string()),
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                State::Failed("Something went wrong while analysing that song.".into())
            }
        };
    }

    fn is_working(&self) -> bool {
        matches!(&self.song, Some(song) if matches!(song.state, State::Working(_)))
    }

    fn start_page(&mut self, ui: &mut Ui) {
        ui.add_space((ui.available_height() * 0.5 - 100.0).max(0.0));
        ui.vertical_centered(|ui| {
            let heading = RichText::new("Drop a song or paste a link");
            ui.label(heading.size(28.0).family(display()));
            ui.add_space(4.0);
            let detail = "You'll get its tempo, time signature and key.";
            ui.label(RichText::new(detail).color(look::TERTIARY));
        });
        ui.add_space(24.0);
        self.composer(ui);
    }

    fn song_page(&mut self, ui: &mut Ui) {
        const COMPOSER: f32 = 100.0;
        let page = ui.available_rect_before_wrap();
        let split = page.bottom() - COMPOSER;
        let above = Rect::from_min_max(page.min, pos2(page.right(), split));
        ui.scope_builder(UiBuilder::new().max_rect(above), |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if let Some(song) = &mut self.song {
                    song.show(ui, &mut self.player);
                }
            });
        });
        let below = Rect::from_min_max(pos2(page.left(), split + 8.0), page.max);
        ui.scope_builder(UiBuilder::new().max_rect(below), |ui| self.composer(ui));
    }

    /// The box that takes a new song.
    fn composer(&mut self, ui: &mut Ui) {
        let frame = Frame::new()
            .fill(look::RAISED)
            .stroke(Stroke::new(1.0, look::BORDER))
            .corner_radius(CornerRadius::same(22))
            .inner_margin(Margin {
                left: 10,
                right: 10,
                top: 14,
                bottom: 10,
            });
        frame.show(ui, |ui| {
            let field = TextEdit::singleline(&mut self.link)
                .hint_text(RichText::new("Paste a YouTube link").color(look::TERTIARY))
                // In line with the button below.
                .frame(Frame::NONE.inner_margin(Margin::symmetric(13, 0)))
                .align(Align2::LEFT_CENTER)
                .desired_width(f32::INFINITY);
            let field = ui.add(field);
            if std::mem::take(&mut self.focus_link) {
                field.request_focus();
            }
            if field.changed() {
                self.link_error = None;
            }
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if look::pill(ui, Icon::Plus, "Choose a file", Kind::Quiet).clicked()
                    && let Some(path) = pick_file()
                {
                    self.start(Source::File(path), ui.ctx());
                }
                if let Some(error) = self.link_error {
                    ui.label(RichText::new(error).size(SMALL).color(look::RED));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ready = !self.link.trim().is_empty();
                    if self.is_working() && !ready {
                        if look::round(ui, Icon::Stop, "Cancel", true).clicked() {
                            self.cancel();
                        }
                        return;
                    }
                    let send = look::round(ui, Icon::Send, "Analyze", ready);
                    if send.clicked() || (entered && ready) {
                        self.start_link(ui.ctx());
                    }
                });
            });
        });
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.collect_result();
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()));
        if let Some(path) = dropped {
            self.start(Source::File(path), ctx);
        }
        if self.player.update() | self.is_working() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let frame = Frame::new().fill(look::SURFACE);
        CentralPanel::default().frame(frame).show(ui, |ui| {
            let strip = drag_strip(ui);
            if let Some(title) = self.song.as_ref().and_then(Entry::title) {
                header(ui, strip, title);
            }
            let width = (strip.width() - 48.0).min(CONTENT_WIDTH);
            let mut page = Rect::from_center_size(ui.max_rect().center(), vec2(width, 0.0));
            page.min.y = strip.bottom();
            page.max.y = ui.max_rect().bottom() - 16.0;
            ui.scope_builder(
                UiBuilder::new()
                    .max_rect(page)
                    .layout(Layout::top_down(Align::Min)),
                |ui| match self.song {
                    Some(_) => self.song_page(ui),
                    None => self.start_page(ui),
                },
            );
        });

        if ui.input(|i| !i.raw.hovered_files.is_empty()) {
            let window = ui.ctx().content_rect();
            ui.painter()
                .rect_filled(window, 0, Color32::from_black_alpha(140));
            let stroke = Stroke::new(2.0, look::BLUE);
            let inside = egui::StrokeKind::Inside;
            ui.painter()
                .rect_stroke(window.shrink(10.0), 16, stroke, inside);
        }
    }

    /// Quitting ends the process without running destructors, which would leave downloads behind.
    fn on_exit(&mut self) {
        if let Some(song) = self.song.take()
            && let State::Working(job) = song.state
        {
            job.progress.cancel();
            let _ = job.outcome.recv_timeout(Duration::from_secs(1));
        }
    }
}

/// The song's title in the middle of the top strip, clear of the window's buttons.
fn header(ui: &Ui, strip: Rect, title: &str) {
    const BUTTONS: f32 = 84.0;
    let font = FontId::new(BODY, bold());
    let text = line(ui, title, font, TEXT, strip.width() - 2.0 * BUTTONS);
    let place = Rect::from_center_size(strip.center(), text.size());
    let response = ui.interact(place, ui.scope_id().with("title"), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, title));
    ui.painter().galley(place.min, text, TEXT);
    let edge = Stroke::new(1.0, look::BORDER);
    ui.painter().hline(strip.x_range(), strip.bottom(), edge);
}

/// The empty strip along the top of the window. Dragging it moves the window.
fn drag_strip(ui: &Ui) -> Rect {
    let mut strip = ui.max_rect();
    strip.max.y = strip.top() + TOOLBAR;
    let response = ui.interact(strip, ui.scope_id().with("strip"), Sense::drag());
    if response.drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    strip
}

fn pick_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Songs and videos", EXTENSIONS)
        .pick_file()
}

impl Entry {
    /// Only known for sure once it's analysed.
    fn title(&self) -> Option<&str> {
        match &self.state {
            State::Done(finished) => Some(&finished.song.title),
            _ => None,
        }
    }

    /// The file name, or the link without its beginning.
    fn origin(&self) -> String {
        match &self.source {
            Source::File(path) => path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            Source::YouTube(url) => {
                let url = url.trim_start_matches("https://");
                url.trim_start_matches("www.").to_owned()
            }
        }
    }

    fn show(&mut self, ui: &mut Ui, player: &mut Player) {
        ui.add_space(20.0);
        request(ui, &self.origin());
        ui.add_space(20.0);
        match &mut self.state {
            State::Working(job) => working(ui, job),
            State::Failed(error) => {
                ui.label(
                    RichText::new("That didn't work")
                        .family(bold())
                        .color(look::RED),
                );
                ui.label(RichText::new(&*error).color(look::SECONDARY));
            }
            State::Done(finished) => {
                if let Some(action) = results(ui, &finished.song.analysis, player.status()) {
                    player.load(|| finished.sound(&self.source));
                    match action {
                        Action::Play(from) => player.play(from),
                        Action::Stop => player.stop(),
                        Action::Metronome(on) => player.set_metronome(on),
                    }
                    ui.ctx().request_repaint();
                }
                if let Some(error) = player.error() {
                    let error = format!("Couldn't play it. {error}");
                    ui.label(RichText::new(error).size(SMALL).color(look::RED));
                }
                finished.offer_audio(ui);
            }
        }
        ui.add_space(12.0);
    }
}

/// What the user asked for, in a bubble on the right.
fn request(ui: &mut Ui, text: &str) {
    let font = FontId::proportional(BODY);
    let text_line = line(ui, text, font, TEXT, ui.available_width() * 0.75);
    let size = vec2(ui.available_width(), 38.0);
    let (row, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, text));
    let mut bubble = row;
    bubble.min.x = row.right() - text_line.size().x - 32.0;
    ui.painter().rect_filled(bubble, 19, look::HOVER);
    let at = bubble.left_center() + vec2(16.0, -text_line.size().y / 2.0);
    ui.painter().galley(at, text_line, TEXT);
}

fn working(ui: &mut Ui, job: &Job) {
    let status = job.progress.status();
    ui.horizontal(|ui| {
        ui.label(look::shimmer(ui, &status.stage));
        if let Some(fraction) = status.fraction {
            let percent = format!("{:.0}%", fraction * 100.0);
            ui.label(RichText::new(percent).color(look::TERTIARY));
        }
    });
    if let Some(fraction) = status.fraction {
        ui.add_space(8.0);
        let (mut bar, _) = ui.allocate_exact_size(vec2(240.0, 3.0), Sense::hover());
        ui.painter().rect_filled(bar, 2, look::PRESSED);
        bar.set_width(bar.width() * fraction);
        ui.painter().rect_filled(bar, 2, TEXT);
    }
}

impl Finished {
    fn sound(&self, source: &Source) -> Sound {
        let result = &self.song.analysis;
        let path = match (&self.song.download, source) {
            (Some(download), _) => download.path.clone(),
            (None, Source::File(path)) => path.clone(),
            // Can't happen, and would only show an error.
            (None, Source::YouTube(_)) => PathBuf::new(),
        };
        Sound {
            path,
            clicks: result.clicks.clone(),
            bpm: result.tempo.map(|t| t.bpm),
            beats_per_bar: result.meter.as_ref().map_or(1, |m| m.beats_per_bar),
        }
    }

    fn offer_audio(&mut self, ui: &mut Ui) {
        let Some(download) = &self.song.download else {
            return;
        };
        ui.add_space(8.0);
        if audio_card(ui, download, self.saved.as_ref())
            && let Some(path) = pick_destination(download)
        {
            self.save(path);
        }
    }

    fn save(&mut self, to: PathBuf) {
        let Some(download) = &self.song.download else {
            return;
        };
        let result = download.save(&to);
        self.saved = Some(result.map(|()| to).map_err(|e| e.to_string()));
    }
}

/// Offers the downloaded audio. Returns true if the user wants to save it.
fn audio_card(ui: &mut Ui, download: &Download, saved: Option<&Result<PathBuf, String>>) -> bool {
    let card = look::card().inner_margin(Margin::symmetric(14, 12));
    let row = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let clicked = look::pill(ui, Icon::Save, "Save audio", Kind::Primary).clicked();
        if let Some(Ok(path)) = saved
            && look::pill(ui, Icon::Folder, SHOW_SAVED, Kind::Quiet).clicked()
        {
            show_in_folder(path);
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let (tile, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
            ui.painter().rect_filled(tile, 10, look::HOVER);
            Icon::Song.paint(ui.painter(), tile.center(), look::SECONDARY);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(Label::new(RichText::new(download.file_name()).family(bold())).truncate());
                let (text, color) = match saved {
                    None => (about(&download.path), look::TERTIARY),
                    Some(Ok(path)) => (format!("Saved to {}", folder(path)), look::TERTIARY),
                    Some(Err(error)) => (error.clone(), look::RED),
                };
                ui.add(Label::new(RichText::new(text).size(SMALL).color(color)).truncate());
            });
        });
        clicked
    };
    card.show(ui, |ui| {
        let size = vec2(ui.available_width(), 38.0);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), row)
            .inner
    })
    .inner
}

/// The kind and size of a file, such as "M4A, 5.3 MB".
fn about(path: &Path) -> String {
    let kind = path.extension().unwrap_or_default().to_string_lossy();
    let bytes = path.metadata().map_or(0, |m| m.len());
    format!("{}, {:.1} MB", kind.to_uppercase(), bytes as f64 / 1e6)
}

fn folder(path: &Path) -> String {
    let folder = path.parent().unwrap_or(path);
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.to_string_lossy().into_owned()
}

fn pick_destination(download: &Download) -> Option<PathBuf> {
    let ending = download.path.extension()?.to_str()?;
    let mut dialog = rfd::FileDialog::new()
        .set_title("Save audio")
        .set_file_name(download.file_name())
        .add_filter("Audio", &[ending]);
    if let Some(folder) = dirs::download_dir() {
        dialog = dialog.set_directory(folder);
    }
    dialog.save_file()
}

fn show_in_folder(path: &Path) {
    let mut command;
    if cfg!(target_os = "macos") {
        command = Command::new("open");
        command.arg("-R").arg(path);
    } else if cfg!(windows) {
        command = Command::new("explorer");
        command.arg("/select,").arg(path);
    } else {
        command = Command::new("xdg-open");
        command.arg(path.parent().unwrap_or(path));
    }
    // It's only a convenience: the path is on screen if this fails.
    let _ = command.spawn();
}

enum Action {
    /// From this many seconds in, or from where it was stopped.
    Play(Option<f32>),
    Stop,
    Metronome(bool),
}

fn results(ui: &mut Ui, result: &Analysis, status: Status) -> Option<Action> {
    let contents = |ui: &mut Ui| {
        // Columns stretch lines of text to fill them; `vertical` puts a stop to that.
        ui.columns(3, |columns| {
            columns[0].vertical(|ui| tempo_column(ui, result.tempo));
            columns[1].vertical(|ui| meter_column(ui, result.meter.as_ref()));
            columns[2].vertical(|ui| key_column(ui, result.key));
        });
        ui.add_space(20.0);
        let played = status.position / result.seconds;
        let clicked = waveform(ui, &result.waveform, played);
        ui.add_space(8.0);
        let pressed = ui.horizontal(|ui| controls(ui, result, status)).inner;
        pressed.or(clicked.map(|part| Action::Play(Some(part * result.seconds))))
    };
    look::card().show(ui, contents).inner
}

fn controls(ui: &mut Ui, result: &Analysis, status: Status) -> Option<Action> {
    let mut action = None;
    if status.playing {
        if look::round(ui, Icon::Stop, "Stop", true).clicked() {
            action = Some(Action::Stop);
        }
    } else if look::round(ui, Icon::Play, "Play", true).clicked() {
        action = Some(Action::Play(None));
    }
    ui.add_space(6.0);
    let mut time = format!("{} / {}", clock(status.position), clock(result.seconds));
    if result.truncated {
        time += &format!(" (first {} minutes)", MAX_SECONDS / 60);
    }
    ui.label(RichText::new(time).size(SMALL).color(look::TERTIARY));
    // Without a beat there's nothing for it to do.
    if result.tempo.is_some() {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let kind = Kind::Toggle(status.metronome);
            if look::pill(ui, Icon::Metronome, "Metronome", kind).clicked() {
                action = Some(Action::Metronome(!status.metronome));
            }
        });
    }
    action
}

fn clock(seconds: f32) -> String {
    let seconds = seconds.round() as u32;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn tempo_column(ui: &mut Ui, tempo: Option<Tempo>) {
    let Some(tempo) = tempo else {
        return unknown(ui, "Tempo", "No steady beat found.");
    };
    let bpm = tempo.bpm;
    // A decimal would be false precision for a tempo that moves.
    let shown = if tempo.range.is_some() {
        format!("{bpm:.0}")
    } else {
        number(bpm)
    };
    answer(ui, "Tempo", format!("{shown} BPM"), |ui, at| {
        text(ui, at, &shown, ANSWER, display());
    });
    let detail = match tempo.range {
        Some((low, high)) => format!("BPM, varying from {low:.0} to {high:.0}"),
        None if bpm >= 120.0 => format!("BPM, or {} in half time", number(bpm / 2.0)),
        None => format!("BPM, or {} in double time", number(bpm * 2.0)),
    };
    ui.label(RichText::new(detail).size(SMALL).color(look::TERTIARY));
}

/// Whole numbers without decimals; anything else to one place.
fn number(bpm: f32) -> String {
    if (bpm - bpm.round()).abs() < 0.15 {
        format!("{bpm:.0}")
    } else {
        format!("{bpm:.1}")
    }
}

fn meter_column(ui: &mut Ui, meter: Option<&Meter>) {
    let Some(meter) = meter else {
        return unknown(ui, "Time signature", "The bars aren't clear.");
    };
    answer(
        ui,
        "Time signature",
        meter.signature.to_string(),
        |ui, at| {
            engrave(ui, at, meter.signature);
        },
    );
    let mut detail = match meter.alternative {
        Some(other) => format!("Sometimes written {other}"),
        None => format!("{} beats to the bar", meter.beats_per_bar),
    };
    if meter.agreement < SURE_AGREEMENT {
        detail.push_str("\nNot certain: many bars didn't fit.");
    }
    ui.label(RichText::new(detail).size(SMALL).color(look::TERTIARY));
}

fn key_column(ui: &mut Ui, key: Option<KeyResult>) {
    let Some(KeyResult { key, confidence }) = key else {
        return unknown(ui, "Key", "No clear key.");
    };
    answer(ui, "Key", key.to_string(), |ui, at| {
        let mut name = key.tonic_name().chars();
        let letter = name.next().map(String::from).unwrap_or_default();
        let mut x = text(ui, at, &letter, ANSWER, display()).right();
        if let Some(accidental) = name.next() {
            let glyph = if accidental == '♯' {
                "\u{E262}"
            } else {
                "\u{E260}"
            };
            // Bravura's accidentals sit on the staff line they mark: centre them on the letter.
            let size = ANSWER * 0.62;
            let ink = glyph_run(ui, glyph, size);
            let middle = at.y - ANSWER * 0.40;
            let origin = vec2(x + 4.0 - ink.1.left(), middle - ink.1.center().y);
            ui.painter().galley(origin.to_pos2(), ink.0, TEXT);
            x += 4.0 + ink.1.width();
        }
        text(
            ui,
            pos2(x + 8.0, at.y),
            key.mode_name(),
            22.0,
            FontFamily::Proportional,
        );
    });
    let detail = if confidence < SURE_KEY {
        // Mixing up major and minor is the commonest mistake.
        format!("Not certain. It may be {}.", key.parallel())
    } else {
        format!("Same notes as {}", key.relative())
    };
    ui.label(RichText::new(detail).size(SMALL).color(look::TERTIARY));
}

/// A heading above a tall space; `paint` draws the answer on the given baseline. `spoken` is what a
/// screen reader says in place of the drawing.
fn answer(ui: &mut Ui, heading: &str, spoken: String, paint: impl FnOnce(&Ui, Pos2)) {
    ui.label(RichText::new(heading).size(SMALL).color(look::SECONDARY));
    let size = vec2(ui.available_width(), 82.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &spoken));
    paint(ui, pos2(rect.left(), rect.bottom() - 18.0));
}

fn unknown(ui: &mut Ui, heading: &str, detail: &str) {
    answer(ui, heading, "Unknown".to_owned(), |ui, at| {
        ui.painter().hline(
            at.x..=at.x + 32.0,
            at.y - ANSWER * 0.35,
            Stroke::new(4.0, look::TERTIARY),
        );
    });
    ui.label(RichText::new(detail).size(SMALL).color(look::TERTIARY));
}

/// Draws text with its baseline and left edge at `at`. Returns the space it takes.
fn text(ui: &Ui, at: Pos2, text: &str, size: f32, family: FontFamily) -> Rect {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::new(size, family), TEXT);
    let ascent = galley
        .rows
        .first()
        .and_then(|r| r.glyphs.first())
        .map_or(0.0, |g| g.pos.y);
    let origin = pos2(at.x, at.y - ascent);
    let rect = Rect::from_min_size(origin, galley.size());
    ui.painter().galley(origin, galley, TEXT);
    rect
}

/// Music glyphs laid out in one line, with the bounds of what is actually drawn.
fn glyph_run(ui: &Ui, glyphs: &str, size: f32) -> (Arc<egui::Galley>, Rect) {
    let format = TextFormat::simple(FontId::new(size, music()), TEXT);
    let galley = ui
        .painter()
        .layout_job(LayoutJob::single_section(glyphs.to_owned(), format));
    let bounds = galley.mesh_bounds;
    (galley, bounds)
}

/// Draws a time signature as it's printed in sheet music: one number stacked on the other.
fn engrave(ui: &Ui, at: Pos2, signature: Signature) {
    let glyphs = |n: u32| -> String {
        n.to_string()
            .bytes()
            .map(|d| char::from_u32(0xE080 + (d - b'0') as u32).unwrap())
            .collect()
    };
    let size = ANSWER * 0.85;
    let top = glyph_run(ui, &glyphs(signature.top), size);
    let bottom = glyph_run(ui, &glyphs(signature.bottom), size);
    let width = top.1.width().max(bottom.1.width());
    let gap = 3.0;
    let mut base = at.y;
    for (galley, ink) in [bottom, top] {
        let left = at.x + (width - ink.width()) / 2.0;
        let origin = pos2(left - ink.left(), base - ink.bottom());
        base -= ink.height() + gap;
        ui.painter().galley(origin, galley, TEXT);
    }
}

/// The loudness of the song from start to end, with the `played` part of it lit. Returns the place
/// the user clicks, also from 0 to 1.
fn waveform(ui: &mut Ui, levels: &[f32], played: f32) -> Option<f32> {
    const STEP: f32 = 4.0;
    let size = vec2(ui.available_width(), 56.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::CLICK);
    response.widget_info(|| WidgetInfo::slider(true, f64::from(played), "Place in the song"));
    let columns = (rect.width() / STEP) as usize;
    for c in 0..columns {
        let from = c * levels.len() / columns;
        let to = ((c + 1) * levels.len() / columns).max(from + 1);
        let level = levels[from..to].iter().copied().fold(0.0, f32::max);
        let center = pos2(rect.left() + (c as f32 + 0.5) * STEP, rect.center().y);
        let bar = Rect::from_center_size(center, vec2(2.0, (level * rect.height()).max(2.0)));
        let lit = (c as f32 + 0.5) / columns as f32 <= played;
        let color = if lit { TEXT } else { look::TERTIARY };
        ui.painter().rect_filled(bar, 1, color);
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let at = response.interact_pointer_pos()?;
    let part = (at.x - rect.left()) / rect.width();
    response.clicked().then(|| part.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    /// A very short WAV file.
    const AUDIO: &[u8] = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x44\xac\0\0\x88\x58\x01\0\
        \x02\0\x10\0data\x08\0\0\0\0\0\x01\0\x02\0\x01\0";

    fn downloaded(title: &str) -> Song {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audio.m4a");
        std::fs::write(&path, AUDIO).unwrap();
        Song {
            title: title.into(),
            analysis: Analysis {
                tempo: Some(Tempo {
                    bpm: 169.3,
                    range: None,
                }),
                meter: None,
                key: None,
                seconds: 330.0,
                truncated: false,
                clicks: Arc::new([]),
                waveform: (0..1200).map(|i| (i % 97) as f32 / 97.0).collect(),
            },
            download: Some(Download {
                title: title.into(),
                path,
                _dir: dir,
            }),
        }
    }

    fn window(song: Song) -> Harness<'static, App> {
        let mut window = Harness::builder()
            .with_size([800.0, 680.0])
            .with_pixels_per_point(2.0)
            .build_eframe(|cc| App::new(&cc.egui_ctx, None));
        let app = window.state_mut();
        app.player.silent = true;
        app.song = Some(Entry {
            source: Source::YouTube("https://www.youtube.com/watch?v=vmDDOFXSgAs".into()),
            state: State::Done(Box::new(Finished { song, saved: None })),
        });
        window.step();
        window.step();
        window
    }

    fn finished(app: &mut App) -> &mut Finished {
        match &mut app.song {
            Some(Entry {
                state: State::Done(finished),
                ..
            }) => finished,
            _ => panic!("not finished"),
        }
    }

    fn save_picture(window: &mut Harness<'static, App>, name: &str) {
        if let Some(folder) = std::env::var_os("DOWNBEAT_SHOTS") {
            let picture = window.render().unwrap();
            picture.save(Path::new(&folder).join(name)).unwrap();
        }
    }

    #[test]
    fn the_icon_can_be_read() {
        let icon = include_bytes!("../assets/icon.png");
        let icon = eframe::icon_data::from_png_bytes(icon).unwrap();
        assert_eq!((icon.width, icon.height), (256, 256));
    }

    #[test]
    fn saves_downloaded_audio() {
        let folder = tempfile::tempdir().unwrap();
        let to = folder.path().join("Take Five.m4a");
        let mut window = window(downloaded("Take Five"));
        window.get_by_label("Save audio");
        window.get_by_label("Take Five.m4a");
        assert!(window.query_by_label(SHOW_SAVED).is_none());
        save_picture(&mut window, "save.png");

        finished(window.state_mut()).save(to.clone());
        window.step();
        window.step();
        window.get_by_label(SHOW_SAVED);
        assert_eq!(std::fs::read(&to).unwrap(), AUDIO);
        save_picture(&mut window, "saved.png");
    }

    #[test]
    fn says_so_when_the_audio_cannot_be_saved() {
        let mut window = window(downloaded("Take Five"));
        finished(window.state_mut()).save("/no/such/folder/song.m4a".into());
        window.step();
        window.step();
        window.get_by_label("Couldn't save to /no/such/folder/song.m4a");
        assert!(window.query_by_label(SHOW_SAVED).is_none());
    }

    #[test]
    fn play_and_metronome_are_separate_switches() {
        let mut window = window(downloaded("Take Five"));
        let press = |window: &mut Harness<'static, App>, label: &str| {
            window.get_by_label(label).click();
            window.step();
            window.step();
            let status = window.state().player.status();
            (status.playing, status.metronome)
        };
        assert_eq!(press(&mut window, "Metronome"), (false, true));
        assert_eq!(press(&mut window, "Metronome"), (false, false));
        assert_eq!(press(&mut window, "Play"), (true, false));
        assert_eq!(press(&mut window, "Metronome"), (true, true));
        save_picture(&mut window, "playing.png");
        assert_eq!(press(&mut window, "Stop"), (false, true));
        window.get_by_label("Play");
    }

    #[test]
    fn another_song_stops_this_one() {
        let mut window = window(downloaded("Take Five"));
        window.state_mut().player.play(None);
        let ctx = window.ctx.clone();
        let app = window.state_mut();
        let old = finished(app).song.download.as_ref().unwrap().path.clone();
        app.start(Source::File("/no/such/song.mp3".into()), &ctx);
        assert_eq!(app.player.status(), Status::default());
        assert!(!old.exists());
    }

    #[test]
    fn clicking_the_waveform_plays_from_there() {
        let mut window = window(downloaded("Take Five"));
        window.get_by_label("Place in the song").click();
        window.step();
        window.step();
        let status = window.state().player.status();
        assert!(status.playing);
        assert!((status.position - 165.0).abs() < 1.0, "{status:?}");
        window.get_by_label("2:45 / 5:30");
        save_picture(&mut window, "halfway.png");
    }

    #[test]
    fn a_long_title_fits_the_smallest_window() {
        let title =
            "Dave Brubeck, The Dave Brubeck Quartet - Take Five (Official Audio) ".repeat(3);
        let mut song = downloaded(&title);
        song.analysis.meter = Some(Meter {
            signature: Signature { top: 12, bottom: 8 },
            beats_per_bar: 4,
            alternative: None,
            agreement: 0.3,
        });
        song.analysis.key = Some(crate::key::KeyResult {
            key: crate::key::Key {
                tonic: 3,
                minor: true,
            },
            confidence: 0.9,
        });
        let mut window = window(song);
        window.set_size(SMALLEST.into());
        window.step();
        window.step();
        let button = window.get_by_label("Save audio").rect();
        let composer = window.get_by_role(egui::accesskit::Role::TextInput).rect();
        assert!(button.right() < SMALLEST[0], "{button:?}");
        assert!(button.bottom() < composer.top() - 14.0, "{button:?}");
        save_picture(&mut window, "small.png");
    }

    #[test]
    fn quitting_deletes_downloads() {
        let mut window = window(downloaded("Take Five"));
        let app = window.state_mut();
        let path = finished(app).song.download.as_ref().unwrap().path.clone();
        assert!(path.exists());
        eframe::App::on_exit(app);
        assert!(!path.exists());
    }
}
