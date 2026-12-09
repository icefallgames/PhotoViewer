//! The photo viewer UI.

use std::path::PathBuf;

use crate::photo::Photo;

pub struct Viewer {
    photo: Option<Photo>,
    /// Message shown when the last photo failed to load.
    error: Option<String>,
    /// A photo to load at the start of the next frame.
    pending: Option<PathBuf>,
    max_texture_side: u32,
}

impl Viewer {
    pub fn new(initial_path: Option<PathBuf>, max_texture_side: u32) -> Self {
        Self {
            photo: None,
            error: None,
            pending: initial_path,
            max_texture_side,
        }
    }

    /// Window title for the current state.
    pub fn title(&self) -> String {
        match self.photo.as_ref().and_then(|p| p.path.file_name()) {
            Some(name) => format!("{} - {}", name.to_string_lossy(), crate::WINDOW_TITLE),
            None => crate::WINDOW_TITLE.to_owned(),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        // Accept files dropped onto the window. If several are dropped, use the first.
        let dropped = ui.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if dropped.is_some() {
            self.pending = dropped;
        }
        if let Some(path) = self.pending.take() {
            self.open(ui.ctx(), path);
        }

        egui::CentralPanel::no_frame().show(ui, |ui| {
            let rect = ui.max_rect();
            if let Some(photo) = &self.photo {
                let pixels_per_point = ui.ctx().pixels_per_point();
                draw_fitted(ui, photo, rect, pixels_per_point);
            } else {
                let message = match &self.error {
                    Some(error) => error.as_str(),
                    None => "Drop a photo here to view it.",
                };
                ui.put(rect, egui::Label::new(message));
            }
        });
    }

    fn open(&mut self, ctx: &egui::Context, path: PathBuf) {
        match Photo::load(ctx, &path, self.max_texture_side) {
            Ok(photo) => {
                self.photo = Some(photo);
                self.error = None;
            }
            Err(err) => {
                self.photo = None;
                self.error = Some(format!("Couldn't open {}:\n{err}", path.display()));
            }
        }
    }
}

/// Draws the photo centered in `rect`, scaled down to fit if it's too big.
/// Smaller photos are shown at their actual pixel size rather than enlarged.
fn draw_fitted(ui: &egui::Ui, photo: &Photo, rect: egui::Rect, pixels_per_point: f32) {
    // Size of the photo in UI points when shown at 1:1 screen pixels.
    let natural = photo.size_in_pixels() / pixels_per_point;
    let scale = (rect.width() / natural.x)
        .min(rect.height() / natural.y)
        .min(1.0);
    let target = egui::Rect::from_center_size(rect.center(), natural * scale);

    egui::Image::from_texture(&photo.texture).paint_at(ui, target);
}
