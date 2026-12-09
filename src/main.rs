// Hide the console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod folder;
mod photo;
mod viewer;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_wgpu::wgpu;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use viewer::Viewer;

const WINDOW_TITLE: &str = "Photo Viewer";

/// GPU state tied to the window's surface.
struct Gpu {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
}

impl Gpu {
    fn new(window: Arc<Window>) -> Self {
        // DirectX 12 is the best fit on Windows: it presents through the Windows compositor,
        // so resizing stays smooth. Vulkan (which wgpu would otherwise pick on many GPUs)
        // shows stretched stale frames while the window is being resized.
        // The WGPU_BACKEND environment variable overrides this, e.g. WGPU_BACKEND=vulkan.
        let preferred = if cfg!(windows) {
            wgpu::Backends::DX12
        } else {
            wgpu::Backends::PRIMARY
        };
        let (surface, adapter) = Self::create_surface_and_adapter(&window, preferred)
            .or_else(|| Self::create_surface_and_adapter(&window, wgpu::Backends::all()))
            .expect("no suitable GPU adapter found");
        #[cfg(debug_assertions)]
        {
            let info = adapter.get_info();
            eprintln!("GPU: {} ({:?})", info.name, info.backend);
        }

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("photo_viewer device"),
            // Allow textures as large as the GPU supports, for big photos.
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("failed to create GPU device");

        let caps = surface.get_capabilities(&adapter);
        // egui outputs gamma-space colors, so prefer a non-sRGB surface format.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);

        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            // Keep at most one frame queued, so what's on screen tracks resizes and input closely.
            desired_maximum_frame_latency: 1,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
        };
        surface.configure(&device, &config);

        Self {
            surface,
            device,
            queue,
            config,
        }
    }

    fn create_surface_and_adapter(
        window: &Arc<Window>,
        backends: wgpu::Backends,
    ) -> Option<(wgpu::Surface<'static>, wgpu::Adapter)> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = backends;
        let instance = wgpu::Instance::new(descriptor.with_env());
        let surface = instance.create_surface(window.clone()).ok()?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
        }))
        .ok()?;
        Some((surface, adapter))
    }

    fn resize(&mut self, width: u32, height: u32) {
        // A minimized window reports a size of 0, which wgpu cannot configure.
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }
}

/// Everything that exists once the window has been created.
struct AppState {
    window: Arc<Window>,
    gpu: Gpu,
    egui_ctx: egui::Context,
    egui_winit: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    viewer: Viewer,
    /// The title currently shown, so it's only updated when it changes.
    title: String,
}

impl AppState {
    fn new(event_loop: &ActiveEventLoop, initial_path: Option<PathBuf>) -> Self {
        let attributes = Window::default_attributes()
            .with_title(WINDOW_TITLE)
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_min_inner_size(LogicalSize::new(320.0, 240.0))
            .with_resizable(true);
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .expect("failed to create window"),
        );

        let gpu = Gpu::new(window.clone());
        let max_texture_side = gpu.device.limits().max_texture_dimension_2d;

        let egui_ctx = egui::Context::default();
        let egui_winit = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            Some(max_texture_side as usize),
        );
        let egui_renderer = egui_wgpu::Renderer::new(
            &gpu.device,
            gpu.config.format,
            egui_wgpu::RendererOptions::default(),
        );

        Self {
            window,
            gpu,
            egui_ctx,
            egui_winit,
            egui_renderer,
            viewer: Viewer::new(initial_path, max_texture_side),
            title: WINDOW_TITLE.to_owned(),
        }
    }

    /// Runs egui and draws a frame. Returns how long egui wants to wait before the next repaint.
    fn redraw(&mut self) -> Duration {
        let raw_input = self.egui_winit.take_egui_input(&self.window);
        let viewer = &mut self.viewer;
        let full_output = self.egui_ctx.run_ui(raw_input, |ui| viewer.ui(ui));

        let title = self.viewer.title();
        if title != self.title {
            self.window.set_title(&title);
            self.title = title;
        }

        self.egui_winit
            .handle_platform_output(&self.window, full_output.platform_output);

        let repaint_delay = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |v| v.repaint_delay);

        let surface_texture = match self.gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                let (w, h) = (self.gpu.config.width, self.gpu.config.height);
                self.gpu.resize(w, h);
                return Duration::ZERO;
            }
            // Timed out, minimized or hidden: skip this frame.
            _ => return repaint_delay,
        };

        let paint_jobs = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.gpu.config.width, self.gpu.config.height],
            pixels_per_point: full_output.pixels_per_point,
        };

        for (id, delta) in &full_output.textures_delta.set {
            self.egui_renderer
                .update_texture(&self.gpu.device, &self.gpu.queue, *id, delta);
        }

        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("egui encoder"),
            });
        let user_commands = self.egui_renderer.update_buffers(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &paint_jobs,
            &screen,
        );

        let view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            self.egui_renderer.render(&mut pass, &paint_jobs, &screen);
        }

        self.gpu
            .queue
            .submit(user_commands.into_iter().chain([encoder.finish()]));
        self.window.pre_present_notify();
        surface_texture.present();

        for id in &full_output.textures_delta.free {
            self.egui_renderer.free_texture(id);
        }

        repaint_delay
    }
}

struct App {
    state: Option<AppState>,
    /// Photo passed on the command line, e.g. by "Open with" in Explorer.
    initial_path: Option<PathBuf>,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_none() {
            self.state = Some(AppState::new(event_loop, self.initial_path.take()));
        }
    }

    fn new_events(&mut self, _event_loop: &ActiveEventLoop, cause: StartCause) {
        // egui asked for a repaint after a delay (e.g. for an animation or tooltip).
        if let StartCause::ResumeTimeReached { .. } = cause {
            if let Some(state) = &self.state {
                state.window.request_redraw();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(state) = &mut self.state else {
            return;
        };

        let response = state.egui_winit.on_window_event(&state.window, &event);

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                state.gpu.resize(size.width, size.height);
                // Draw the new size right away, while Windows is still handling the resize.
                // Waiting for a separate redraw request lets Windows show the old frame
                // stretched to the new size first, which makes the photo jiggle.
                if size.width > 0 && size.height > 0 {
                    paint(state, event_loop);
                }
            }
            WindowEvent::RedrawRequested => paint(state, event_loop),
            _ => {
                if response.repaint {
                    state.window.request_redraw();
                }
            }
        }
    }
}

/// Draws a frame, then schedules the next one for when egui wants it.
fn paint(state: &mut AppState, event_loop: &ActiveEventLoop) {
    let delay = state.redraw();
    if delay.is_zero() {
        state.window.request_redraw();
        event_loop.set_control_flow(ControlFlow::Wait);
    } else if let Some(when) = Instant::now().checked_add(delay) {
        event_loop.set_control_flow(ControlFlow::WaitUntil(when));
    } else {
        event_loop.set_control_flow(ControlFlow::Wait);
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);
    event_loop
        .run_app(&mut App {
            state: None,
            initial_path: std::env::args_os().nth(1).map(PathBuf::from),
        })
        .expect("event loop error");
}
