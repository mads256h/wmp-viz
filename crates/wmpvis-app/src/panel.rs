//! The parameter panel (O): the visualization's parameters
//! (`wmpvis_core::params`) as egui controls over the right of the frame, and
//! custom presets made from them, kept in `presets.txt` in the user's config folder
//! (the same text `wmpvis_core::params::write_customs` writes).
//!
//! egui draws on the GPU path only, with a small renderer of its own here
//! (egui-wgpu follows another wgpu version): textured triangles, premultiplied
//! alpha, blended in gamma space as egui expects on a target without sRGB encoding.

use std::collections::HashMap;
use std::path::PathBuf;

use egui::epaint::{ClippedPrimitive, ImageData, Primitive, TextureId, textures::TexturesDelta};
use winit::event::WindowEvent;
use winit::window::Window;
use wmpvis_core::Visualization;
use wmpvis_core::params::{self, Custom, Kind as PKind};

/// What a run of the panel's UI asks of the app.
#[derive(Default)]
pub struct Changes {
    /// The preset or a value changed (the title, a frame).
    pub preset: bool,
    /// egui wants another frame soon (an animation, a held key).
    pub repaint: bool,
}

pub struct Panel {
    pub open: bool,
    ctx: egui::Context,
    state: egui_winit::State,
    renderer: Option<Renderer>,
    /// Texture changes not yet painted (a frame may be run and not shown).
    pending: TexturesDelta,
    /// The last run's triangles.
    prims: Vec<ClippedPrimitive>,
    ppp: f32,
    customs: Vec<Custom>,
    /// The custom preset applied last (its name), until another preset is chosen.
    pub active: Option<String>,
    name: String,
    message: String,
    /// Sliders for numbers without a range: the range picked when first shown,
    /// kept while the list keeps its shape.
    ranges: HashMap<String, (f64, f64)>,
    shape: String,
}

impl Panel {
    pub fn new(window: &Window) -> Self {
        let ctx = egui::Context::default();
        ctx.set_visuals(egui::Visuals::dark());
        let state = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        Self {
            open: false,
            ctx,
            state,
            renderer: None,
            pending: TexturesDelta::default(),
            prims: Vec::new(),
            ppp: 1.0,
            customs: load_customs(),
            active: None,
            name: String::new(),
            message: String::new(),
            ranges: HashMap::new(),
            shape: String::new(),
        }
    }

    /// Passes a window event on; true if the panel takes it (the app should not).
    pub fn on_event(&mut self, window: &Window, event: &WindowEvent) -> (bool, bool) {
        let r = self.state.on_window_event(window, event);
        (self.open && r.consumed, self.open && r.repaint)
    }

    /// The panel has the keyboard (a text box is being typed in).
    pub fn wants_keyboard(&self) -> bool {
        self.open && self.ctx.egui_wants_keyboard_input()
    }

    /// The pointer is over the panel.
    pub fn pointer_over(&self) -> bool {
        self.open && self.ctx.is_pointer_over_egui()
    }

    /// Runs the UI for a frame (when open), editing `vis`, `kind` its id.
    pub fn run(&mut self, window: &Window, vis: &mut dyn Visualization, kind: &str) -> Changes {
        let mut changes = Changes::default();
        if !self.open {
            self.prims.clear();
            return changes;
        }
        let input = self.state.take_egui_input(window);
        let ctx = self.ctx.clone();
        let output = ctx.run_ui(input, |ui| {
            egui::Panel::right("parameters").resizable(true).default_size(330.0).show(ui, |ui| {
                self.ui(ui, vis, kind, &mut changes);
            });
        });
        self.state.handle_platform_output(window, output.platform_output);
        self.pending.append(output.textures_delta);
        self.ppp = output.pixels_per_point;
        self.prims = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        changes.repaint = output.viewport_output.values().any(|v| v.repaint_delay.is_zero());
        changes
    }

    fn ui(&mut self, ui: &mut egui::Ui, vis: &mut dyn Visualization, kind: &str, changes: &mut Changes) {
        ui.horizontal(|ui| {
            ui.heading("Parameters");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("×").on_hover_text("Close (O)").clicked() {
                    self.open = false;
                }
            });
        });
        self.preset_row(ui, vis, kind, changes);
        ui.separator();
        let list = vis.params();
        let shape: String = list.iter().map(|p| format!("{}:{:?};", p.id, std::mem::discriminant(&p.kind))).collect();
        if shape != self.shape {
            self.shape = shape;
            self.ranges.clear();
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ui.available_height() - 70.0).show(
            ui,
            |ui| {
                if list.is_empty() {
                    ui.label("No parameters for this visualization yet.");
                }
                let mut i = 0;
                while i < list.len() {
                    let group = list[i].group.clone();
                    let end = list[i..].iter().position(|p| p.group != group).map_or(list.len(), |n| i + n);
                    egui::CollapsingHeader::new(&group).id_salt(("group", &group)).default_open(true).show(ui, |ui| {
                        egui::Grid::new(("grid", &group)).num_columns(2).striped(false).show(ui, |ui| {
                            for (k, p) in list.iter().enumerate().take(end).skip(i) {
                                if self.control(ui, vis, k, p) {
                                    changes.preset = true;
                                }
                                ui.end_row();
                            }
                        });
                    });
                    i = end;
                }
            },
        );
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Reset").on_hover_text("The preset's own values again").clicked() {
                match self.customs.iter().find(|c| Some(&c.name) == self.active.as_ref() && c.vis == kind) {
                    Some(c) => {
                        c.apply(vis);
                    }
                    None => {
                        vis.select_preset(vis.current_preset());
                    }
                }
                changes.preset = true;
            }
            if let Some(name) = self.active.clone()
                && ui.button(format!("Delete “{name}”")).clicked()
            {
                self.customs.retain(|c| !(c.vis == kind && c.name == name));
                self.active = None;
                self.message = store_customs(&self.customs);
                changes.preset = true;
            }
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.name).hint_text("Preset name").desired_width(170.0));
            if ui.button("Save as preset").clicked() && !self.name.trim().is_empty() {
                let name = self.name.trim().to_string();
                self.customs.retain(|c| !(c.vis == kind && c.name == name));
                self.customs.push(Custom {
                    vis: kind.into(),
                    name: name.clone(),
                    base: vis.current_preset(),
                    values: params::save(vis),
                });
                self.message = store_customs(&self.customs);
                self.active = Some(name);
                self.name.clear();
                changes.preset = true;
            }
        });
        if !self.message.is_empty() {
            ui.label(egui::RichText::new(&self.message).small());
        }
    }

    /// The preset menu: the stock presets, then the custom ones.
    fn preset_row(&mut self, ui: &mut egui::Ui, vis: &mut dyn Visualization, kind: &str, changes: &mut Changes) {
        let names = vis.preset_names();
        let mine: Vec<usize> = (0..self.customs.len()).filter(|&i| self.customs[i].vis == kind).collect();
        if names.len() < 2 && mine.is_empty() {
            return;
        }
        let current = match &self.active {
            Some(n) => n.clone(),
            None => names.get(vis.current_preset()).copied().unwrap_or("").to_string(),
        };
        let mut pick = None;
        egui::ComboBox::from_id_salt("preset").selected_text(current).width(240.0).show_ui(ui, |ui| {
            for (i, n) in names.iter().enumerate() {
                if ui.selectable_label(self.active.is_none() && i == vis.current_preset(), *n).clicked() {
                    pick = Some(Err(i));
                }
            }
            if !mine.is_empty() {
                ui.separator();
                ui.label(egui::RichText::new("My presets").small());
                for &i in &mine {
                    let c = &self.customs[i];
                    if ui.selectable_label(self.active.as_ref() == Some(&c.name), &c.name).clicked() {
                        pick = Some(Ok(i));
                    }
                }
            }
        });
        match pick {
            Some(Err(i)) => {
                self.active = None;
                vis.select_preset(i);
                changes.preset = true;
            }
            Some(Ok(i)) => {
                if self.customs[i].apply(vis) {
                    self.active = Some(self.customs[i].name.clone());
                }
                changes.preset = true;
            }
            None => {}
        }
    }

    /// One parameter's label and control; true if it changed.
    fn control(&mut self, ui: &mut egui::Ui, vis: &mut dyn Visualization, i: usize, p: &params::Param) -> bool {
        let Some(old) = vis.param(i) else { return false };
        let mut v = old;
        match &p.kind {
            PKind::Bool => {
                ui.label("");
                let mut b = v != 0.0;
                ui.checkbox(&mut b, &p.label);
                v = b as u8 as f64;
            }
            PKind::Color => {
                ui.label(&p.label);
                let c = v as u32;
                let mut rgb = [c as u8, (c >> 8) as u8, (c >> 16) as u8];
                ui.color_edit_button_srgb(&mut rgb);
                v = (rgb[0] as u32 | (rgb[1] as u32) << 8 | (rgb[2] as u32) << 16) as f64;
            }
            PKind::Choice(names) => {
                ui.label(&p.label);
                let mut k = v as usize;
                egui::ComboBox::from_id_salt(("choice", &p.id))
                    .selected_text(names.get(k).copied().unwrap_or(""))
                    .width(170.0)
                    .show_ui(ui, |ui| {
                        for (n, name) in names.iter().enumerate() {
                            ui.selectable_value(&mut k, n, *name);
                        }
                    });
                v = k as f64;
            }
            PKind::Int { min, max } => {
                ui.label(&p.label);
                let mut n = v as i64;
                ui.add(egui::Slider::new(&mut n, *min..=*max));
                v = n as f64;
            }
            PKind::Float { min, max } => {
                ui.label(&p.label);
                let (lo, hi) = if min < max {
                    (*min, *max)
                } else {
                    // No range: the value's size either side of 0 (see the page's panel).
                    *self.ranges.entry(p.id.clone()).or_insert_with(|| {
                        let span = 10f64.powf((2.0 * v.abs()).max(1.0).log10().ceil());
                        if v >= 0.0 && span > 1.0 { (0.0, span) } else { (-span, span) }
                    })
                };
                ui.add(egui::Slider::new(&mut v, lo..=hi).clamping(egui::SliderClamping::Never).max_decimals(7));
            }
        }
        v != old && vis.set_param(i, v)
    }

    /// Draws the last run's panel into `view` (after the frame).
    pub fn paint(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        size: (u32, u32),
    ) {
        let r = self.renderer.get_or_insert_with(|| Renderer::new(device, format));
        r.update_textures(device, queue, std::mem::take(&mut self.pending));
        if self.open {
            r.draw(device, queue, encoder, view, size, self.ppp, &self.prims);
        }
    }
}

/// `presets.txt` in the user's config folder.
fn presets_path() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.map(|b| b.join("wmpvis").join("presets.txt"))
}

fn load_customs() -> Vec<Custom> {
    presets_path().and_then(|p| std::fs::read_to_string(p).ok()).map_or_else(Vec::new, |t| params::read_customs(&t))
}

/// Writes the custom presets; what happened, for the panel.
fn store_customs(list: &[Custom]) -> String {
    let Some(path) = presets_path() else { return "nowhere to save presets (no config folder)".into() };
    let r = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|_| std::fs::write(&path, params::write_customs(list)));
    match r {
        Ok(()) => format!("saved in {}", path.display()),
        Err(e) => format!("cannot save {}: {e}", path.display()),
    }
}

const SHADER: &str = r"
struct Out { @builtin(position) pos: vec4f, @location(0) uv: vec2f, @location(1) color: vec4f };
@group(0) @binding(0) var<uniform> screen: vec4f;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;
@vertex fn vs(@location(0) pos: vec2f, @location(1) uv: vec2f, @location(2) color: u32) -> Out {
    var o: Out;
    o.pos = vec4f(2.0 * pos.x / screen.x - 1.0, 1.0 - 2.0 * pos.y / screen.y, 0.0, 1.0);
    o.uv = uv;
    o.color = unpack4x8unorm(color);
    return o;
}
@fragment fn fs(i: Out) -> @location(0) vec4f {
    return i.color * textureSample(tex, samp, i.uv);
}
";

/// egui's triangles on wgpu.
struct Renderer {
    pipeline: wgpu::RenderPipeline,
    screen: wgpu::Buffer,
    screen_group: wgpu::BindGroup,
    tex_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    textures: HashMap<TextureId, (wgpu::Texture, wgpu::BindGroup)>,
    vertices: Option<wgpu::Buffer>,
    indices: Option<wgpu::Buffer>,
}

impl Renderer {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("panel"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let screen_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("panel screen"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("panel texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("panel"),
            bind_group_layouts: &[Some(&screen_layout), Some(&tex_layout)],
            immediate_size: 0,
        });
        let premultiplied = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("panel"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 20,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Uint32],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(premultiplied),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let screen = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("panel screen"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let screen_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("panel screen"),
            layout: &screen_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: screen.as_entire_binding() }],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("panel"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            screen,
            screen_group,
            tex_layout,
            sampler,
            textures: HashMap::new(),
            vertices: None,
            indices: None,
        }
    }

    fn update_textures(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, mut delta: TexturesDelta) {
        for (id, d) in delta.set.drain().flat_map(|(id, ds)| ds.into_iter().map(move |d| (id, d))) {
            let ImageData::Color(image) = &d.image;
            let [w, h] = image.resolution();
            let bytes: Vec<u8> = image.pixels().iter().flat_map(|c| c.to_array()).collect();
            if d.pos.is_none() || !self.textures.contains_key(&id) {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("panel"),
                    size: wgpu::Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                let view = texture.create_view(&Default::default());
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("panel texture"),
                    layout: &self.tex_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    ],
                });
                self.textures.insert(id, (texture, group));
            }
            let [x, y] = d.pos.unwrap_or([0, 0]);
            let (texture, _) = &self.textures[&id];
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: x as u32, y: y as u32, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &bytes,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w as u32), rows_per_image: None },
                wgpu::Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 },
            );
        }
        for id in delta.free.drain() {
            self.textures.remove(&id);
        }
    }

    /// A buffer of at least `size` bytes in `slot`, made anew when too small.
    fn buffer<'a>(
        device: &wgpu::Device,
        slot: &'a mut Option<wgpu::Buffer>,
        size: u64,
        usage: wgpu::BufferUsages,
    ) -> &'a wgpu::Buffer {
        if slot.as_ref().is_none_or(|b| b.size() < size) {
            *slot = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("panel"),
                size: size.next_power_of_two().max(4096),
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        slot.as_ref().unwrap()
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        (w, h): (u32, u32),
        ppp: f32,
        prims: &[ClippedPrimitive],
    ) {
        // All meshes in one vertex and one index buffer.
        let mut verts: Vec<u8> = Vec::new();
        let mut idx: Vec<u8> = Vec::new();
        let mut draws = Vec::new();
        for p in prims {
            let Primitive::Mesh(m) = &p.primitive else { continue };
            if m.indices.is_empty() || !self.textures.contains_key(&m.texture_id) {
                continue;
            }
            let base = (verts.len() / 20) as i32;
            for v in &m.vertices {
                for f in [v.pos.x, v.pos.y, v.uv.x, v.uv.y] {
                    verts.extend_from_slice(&f.to_le_bytes());
                }
                verts.extend_from_slice(&v.color.to_array());
            }
            let first = (idx.len() / 4) as u32;
            for i in &m.indices {
                idx.extend_from_slice(&i.to_le_bytes());
            }
            // The clip rectangle in pixels.
            let c = p.clip_rect;
            let x0 = ((c.min.x * ppp).round().max(0.0) as u32).min(w);
            let y0 = ((c.min.y * ppp).round().max(0.0) as u32).min(h);
            let x1 = ((c.max.x * ppp).round().max(0.0) as u32).min(w);
            let y1 = ((c.max.y * ppp).round().max(0.0) as u32).min(h);
            if x1 > x0 && y1 > y0 {
                draws.push((m.texture_id, base, first..first + m.indices.len() as u32, [x0, y0, x1 - x0, y1 - y0]));
            }
        }
        if draws.is_empty() {
            return;
        }
        let vb = Self::buffer(device, &mut self.vertices, verts.len() as u64, wgpu::BufferUsages::VERTEX);
        queue.write_buffer(vb, 0, &verts);
        let ib = Self::buffer(device, &mut self.indices, idx.len() as u64, wgpu::BufferUsages::INDEX);
        queue.write_buffer(ib, 0, &idx);
        let screen = [w as f32 / ppp, h as f32 / ppp, 0.0, 0.0];
        queue.write_buffer(&self.screen, 0, &screen.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("panel"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.screen_group, &[]);
        pass.set_vertex_buffer(0, self.vertices.as_ref().unwrap().slice(..));
        pass.set_index_buffer(self.indices.as_ref().unwrap().slice(..), wgpu::IndexFormat::Uint32);
        for (tex, base, range, [x, y, cw, ch]) in draws {
            pass.set_scissor_rect(x, y, cw, ch);
            pass.set_bind_group(1, &self.textures[&tex].1, &[]);
            pass.draw_indexed(range, base, 0..1);
        }
    }
}
