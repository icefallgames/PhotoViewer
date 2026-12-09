//! The photo viewer UI.

use std::path::PathBuf;

use egui::{Key, Pos2, Rect, Vec2};

use crate::folder::{self, Direction};
use crate::photo::Photo;

/// Largest zoom, in screen pixels per photo pixel.
const MAX_ZOOM: f32 = 16.0;
/// Zoom factor for one notch of the mouse wheel.
const WHEEL_ZOOM_STEP: f32 = 1.2;
/// Touchpads scroll in points rather than wheel notches; this many points count as one notch.
const POINTS_PER_WHEEL_NOTCH: f32 = 50.0;

pub struct Viewer {
    /// The file being shown, even if it failed to load, so arrow keys can move on from it.
    current: Option<PathBuf>,
    photo: Option<Photo>,
    /// Message shown when the last photo failed to load.
    error: Option<String>,
    /// A photo to load at the start of the next frame.
    pending: Option<PathBuf>,
    max_texture_side: u32,
    view: View,
}

/// How the current photo is zoomed and scrolled.
#[derive(Default)]
struct View {
    /// Screen pixels per photo pixel, or `None` to fit the photo to the window.
    zoom: Option<f32>,
    /// Scroll position in points: how far the visible area is from the photo's top-left corner.
    offset: Vec2,
}

impl Viewer {
    pub fn new(initial_path: Option<PathBuf>, max_texture_side: u32) -> Self {
        Self {
            current: None,
            photo: None,
            error: None,
            pending: initial_path,
            max_texture_side,
            view: View::default(),
        }
    }

    /// Window title for the current state.
    pub fn title(&self) -> String {
        match self.current.as_ref().and_then(|path| path.file_name()) {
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

        // Left/right arrows step through the photos in the current photo's folder.
        let direction = ui.input(|i| {
            if i.key_pressed(Key::ArrowRight) {
                Some(Direction::Next)
            } else if i.key_pressed(Key::ArrowLeft) {
                Some(Direction::Previous)
            } else {
                None
            }
        });
        if let (Some(direction), Some(current), None) = (direction, &self.current, &self.pending) {
            match folder::neighbor(current, direction) {
                Ok(next) => self.pending = next,
                // The folder may have been deleted or become unreachable: stay put.
                Err(err) => eprintln!("Couldn't read {}: {err}", current.display()),
            }
        }

        if let Some(path) = self.pending.take() {
            self.open(ui.ctx(), path);
        }

        egui::CentralPanel::no_frame().show(ui, |ui| {
            if let Some(photo) = &self.photo {
                self.view.ui(ui, photo);
            } else {
                let message = match &self.error {
                    Some(error) => error.as_str(),
                    None => "Drop a photo here to view it.",
                };
                ui.put(ui.max_rect(), egui::Label::new(message));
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
        self.view = View::default();
        self.current = Some(path);
    }
}

impl View {
    /// Shows `photo` filling `ui`, with mouse-wheel zoom, drag to pan, and scroll bars
    /// on the axes where the zoomed photo is larger than the window.
    fn ui(&mut self, ui: &mut egui::Ui, photo: &Photo) {
        let viewport = ui.max_rect();
        let pixels_per_point = ui.ctx().pixels_per_point();
        let photo_pixels = photo.size_in_pixels();

        // The smallest zoom: the whole photo fits in the window, but small photos
        // are never enlarged past their actual size.
        let viewport_pixels = viewport.size() * pixels_per_point;
        let fit = (viewport_pixels.x / photo_pixels.x)
            .min(viewport_pixels.y / photo_pixels.y)
            .min(1.0);
        let max_zoom = MAX_ZOOM.max(fit);

        // The window may have grown since the zoom was chosen.
        if self.zoom.is_some_and(|zoom| zoom <= fit) {
            self.zoom = None;
        }
        let mut zoom = self.zoom.unwrap_or(fit);
        let mut offset = self.offset;
        // Size of the photo on screen, in points, at a given zoom.
        let size_at = |zoom: f32| photo_pixels * zoom / pixels_per_point;

        // Drag the photo to pan. This is registered before the scroll area,
        // so the scroll bars (added later, on top) still get their own drags.
        let pan = ui.interact(viewport, ui.id().with("pan"), egui::Sense::drag());
        offset -= pan.drag_delta();

        // Zoom with the mouse wheel, keeping the point under the cursor in place.
        let wheel = wheel_zoom_factor(ui);
        if wheel != 1.0
            && let Some(pointer) = ui.input(|i| i.pointer.hover_pos())
            && viewport.contains(pointer)
        {
            let new_zoom = (zoom * wheel).clamp(fit, max_zoom);
            offset = zoom_about(
                pointer - viewport.min,
                viewport.size(),
                offset,
                size_at(zoom),
                size_at(new_zoom),
            );
            zoom = new_zoom;
            self.zoom = (new_zoom > fit).then_some(new_zoom);
        }

        let photo_size = size_at(zoom);
        let max_offset = (photo_size - viewport.size()).max(Vec2::ZERO);
        offset = offset.clamp(Vec2::ZERO, max_offset);

        let output = egui::ScrollArea::both()
            .auto_shrink(false)
            // The wheel zooms and dragging is handled above; scroll bars only scroll.
            .scroll_source(egui::scroll_area::ScrollSource::SCROLL_BAR)
            .scroll_offset(offset)
            .show_viewport(ui, |ui, _visible| {
                ui.set_min_size(photo_size.max(viewport.size()));
                let top_left: Pos2 =
                    ui.max_rect().min + centering_margin(photo_size, viewport.size());
                egui::Image::from_texture(&photo.texture)
                    .paint_at(ui, Rect::from_min_size(top_left, photo_size));
            });
        // Picks up any scrolling done with the scroll bars.
        self.offset = output.state.offset;

        if max_offset != Vec2::ZERO && pan.hovered() {
            ui.ctx().set_cursor_icon(if pan.dragged() {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
    }
}

/// The combined zoom factor of this frame's mouse-wheel and pinch input: above 1 zooms in.
fn wheel_zoom_factor(ui: &egui::Ui) -> f32 {
    ui.input(|input| {
        input.events.iter().fold(1.0, |factor, event| match event {
            egui::Event::MouseWheel { unit, delta, .. } => {
                let notches = match unit {
                    egui::MouseWheelUnit::Line => delta.y,
                    egui::MouseWheelUnit::Point => delta.y / POINTS_PER_WHEEL_NOTCH,
                    egui::MouseWheelUnit::Page => delta.y * 3.0,
                };
                factor * WHEEL_ZOOM_STEP.powf(notches)
            }
            // Touchpad pinch.
            egui::Event::Zoom(zoom) => factor * zoom,
            _ => factor,
        })
    })
}

/// Space to leave on each side to center a photo of `photo_size` in `viewport_size`.
/// Zero on axes where the photo is larger, which are scrolled instead.
fn centering_margin(photo_size: Vec2, viewport_size: Vec2) -> Vec2 {
    ((viewport_size - photo_size) / 2.0).max(Vec2::ZERO)
}

/// Returns the scroll offset that keeps the photo point at `cursor` (relative to the
/// viewport's top-left corner) under the cursor when the photo resizes from `old_size`
/// to `new_size`. The result may be out of range and should be clamped.
fn zoom_about(
    cursor: Vec2,
    viewport_size: Vec2,
    offset: Vec2,
    old_size: Vec2,
    new_size: Vec2,
) -> Vec2 {
    // Photo's top-left corner relative to the viewport, before zooming.
    let old_top_left = centering_margin(old_size, viewport_size) - offset;
    // Where the cursor is on the photo, as a fraction of its size.
    let anchor = (cursor - old_top_left) / old_size;
    let new_top_left = cursor - anchor * new_size;
    centering_margin(new_size, viewport_size) - new_top_left
}
