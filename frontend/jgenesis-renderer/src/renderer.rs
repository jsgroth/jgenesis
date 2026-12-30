mod capture;
mod led;
mod ntsc;
mod shaders;

use crate::config;
use crate::config::{FrameRotation, PreprocessShader, RendererConfig, VSyncMode};
use crate::renderer::capture::{
    CaptureState, ConsoleCapturingShader, EmulatorCapturingShader, EmulatorCapturingShaderArgs,
};
use crate::renderer::led::LedPipeline;
use crate::renderer::ntsc::{NtscShader, NtscShaderVariant};
use crate::renderer::shaders::{
    BlurShader, ColorCorrectionShader, FrameBlendShader, PrescaleShader, UpscaleShader,
};
#[cfg(feature = "ttf")]
use crate::ttf;
pub use capture::{CaptureAbortReason, ReadCapturedFrameCallback, ReadCapturedFrameError};
pub use capture::{CaptureFrameInfo, RendererCaptureOutput};
use jgenesis_common::frontend::{
    Color, DisplayArea, DisplayInfo, FiniteF64, FrameSize, FrameTiming, RenderFrameOptions,
    RenderFrameOptionsHashable, Renderer,
};
use jgenesis_common::timeutils;
use raw_window_handle::{HandleError, HasDisplayHandle, HasWindowHandle};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Debug;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use std::{cmp, iter};
use thiserror::Error;
use wgpu::util::DeviceExt;

// Texture usages that some shaders require on input texture
static REQUIRED_TEXTURE_USAGES: LazyLock<wgpu::TextureUsages> = LazyLock::new(|| {
    wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::STORAGE_BINDING
});

const PREFERRED_SURFACE_FORMATS_SRGB: [wgpu::TextureFormat; 4] = [
    wgpu::TextureFormat::Bgra8UnormSrgb,
    wgpu::TextureFormat::Rgba8UnormSrgb,
    wgpu::TextureFormat::Bgra8Unorm,
    wgpu::TextureFormat::Rgba8Unorm,
];

const PREFERRED_SURFACE_FORMATS_NON_SRGB: [wgpu::TextureFormat; 4] = [
    wgpu::TextureFormat::Bgra8Unorm,
    wgpu::TextureFormat::Rgba8Unorm,
    wgpu::TextureFormat::Bgra8UnormSrgb,
    wgpu::TextureFormat::Rgba8UnormSrgb,
];

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    position: [f32; 2],
    texture_coords: [f32; 2],
}

impl Vertex {
    const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2];

    fn buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }
}

const VERTICES: [Vertex; 4] = [
    Vertex { position: [-1.0, -1.0], texture_coords: [0.0, 1.0] },
    Vertex { position: [1.0, -1.0], texture_coords: [1.0, 1.0] },
    Vertex { position: [-1.0, 1.0], texture_coords: [0.0, 0.0] },
    Vertex { position: [1.0, 1.0], texture_coords: [1.0, 0.0] },
];

trait PipelineShader {
    #[allow(unused_variables)]
    fn prepare(&mut self, device: &wgpu::Device, options: &RenderFrameOptions) {}

    fn draw(&mut self, encoder: &mut wgpu::CommandEncoder);

    fn output_texture(&self) -> &Arc<wgpu::Texture>;

    fn reset_interframe_state(&mut self) {}
}

impl FrameRotation {
    fn rotate_frame_size_and_aspect_ratio(
        self,
        size: FrameSize,
        pixel_aspect_ratio: Option<FiniteF64>,
    ) -> (FrameSize, Option<FiniteF64>) {
        match self {
            Self::None | Self::OneEighty => (size, pixel_aspect_ratio),
            Self::Clockwise | Self::Counterclockwise => {
                let rotated_size = FrameSize { width: size.height, height: size.width };
                let rotated_par =
                    pixel_aspect_ratio.and_then(|par| FiniteF64::try_from(1.0 / par.get()).ok());

                (rotated_size, rotated_par)
            }
        }
    }

    fn rotate_display_area_size(self, area: DisplayArea) -> (u32, u32) {
        match self {
            Self::None | Self::OneEighty => (area.width, area.height),
            Self::Clockwise | Self::Counterclockwise => (area.height, area.width),
        }
    }

    fn rotate_texture_coords(self, [x, y]: [f32; 2]) -> [f32; 2] {
        // Rotation is reversed because input coordinates are position in the rotated frame, and
        // return value should be position in the original frame
        match self {
            Self::None => [x, y],
            Self::Clockwise => [y, 1.0 - x],
            Self::OneEighty => [1.0 - x, 1.0 - y],
            Self::Counterclockwise => [1.0 - y, x],
        }
    }
}

struct RenderingPipeline {
    frame_size: FrameSize,
    display_area: DisplayArea,
    rotation: FrameRotation,
    input_texture: Arc<wgpu::Texture>,
    shader_pipeline: Vec<Box<dyn PipelineShader>>,
    vertex_buffer: wgpu::Buffer,
    render_bind_group: Arc<wgpu::BindGroup>,
    render_pipeline: wgpu::RenderPipeline,
    led_pipeline: Option<LedPipeline>,
    multisample_output: Option<wgpu::Texture>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderResult {
    None,
    SuboptimalSurface,
}

impl RenderingPipeline {
    #[allow(clippy::too_many_arguments)]
    fn create(
        device: &wgpu::Device,
        shaders: &Shaders,
        window_size: WindowSize,
        frame_size: FrameSize,
        options: &RenderFrameOptions,
        surface_config: &wgpu::SurfaceConfiguration,
        renderer_config: RendererConfig,
        mut capture_state: Option<&mut CaptureState>,
    ) -> Self {
        fn current_output_texture(
            pipeline: &[Box<dyn PipelineShader>],
            input: &Arc<wgpu::Texture>,
        ) -> Arc<wgpu::Texture> {
            Arc::clone(pipeline.last().map_or(input, |shader| shader.output_texture()))
        }

        let limits = device.limits();

        let input_texture = Arc::new(device.create_texture(&wgpu::TextureDescriptor {
            label: "input_texture".into(),
            size: wgpu::Extent3d {
                width: frame_size.width,
                height: frame_size.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: *REQUIRED_TEXTURE_USAGES | wgpu::TextureUsages::COPY_DST,
            view_formats: &[wgpu::TextureFormat::Rgba8UnormSrgb],
        }));

        // For 90/270 degree rotations, compute display area based on swapped frame width/height and
        // inverted aspect ratio
        let (rotated_frame_size, rotated_aspect_ratio) = renderer_config
            .frame_rotation
            .rotate_frame_size_and_aspect_ratio(frame_size, options.pixel_aspect_ratio);
        let display_area = determine_display_area(
            window_size,
            rotated_frame_size,
            rotated_aspect_ratio,
            renderer_config.force_integer_height_scaling,
        );

        // Pipeline shaders (all optional):
        //   1. Color correction
        //   2. Anti-dither
        //   3. Frame blending
        //   4. NTSC composite / Upscaling / Horizontal blur
        //   5. Prescale / Scanlines
        // If capturing is enabled, capture after frame blending (console native output) or after
        // final shader (final emulator output)
        let mut shader_pipeline: Vec<Box<dyn PipelineShader>> = Vec::new();

        macro_rules! current_output_texture {
            () => {
                current_output_texture(&shader_pipeline, &input_texture)
            };
        }

        // GBC/GBA color correction
        if let Some(color_correction_shader) = ColorCorrectionShader::create(
            options.color_correction,
            &current_output_texture!(),
            device,
            shaders,
        ) {
            log::debug!("Adding color correction shader");
            shader_pipeline.push(Box::new(color_correction_shader));
        }

        // Anti-dither
        if !renderer_config.preprocess_shader.exclude_anti_dither()
            && let Some(anti_dither_shader) = BlurShader::create_anti_dither(
                renderer_config.anti_dither_shader,
                device,
                &current_output_texture!(),
                shaders,
            )
        {
            log::debug!("Adding anti-dither shader");
            shader_pipeline.push(Box::new(anti_dither_shader));
        }

        // Frame blending
        if options.frame_blending {
            log::debug!("Adding frame blending shader");
            shader_pipeline.push(Box::new(FrameBlendShader::create(
                current_output_texture!(),
                device,
                shaders,
            )));
        }

        // Video capture (console native)
        if let Some(capture_state) = &mut capture_state
            && capture_state.output() == RendererCaptureOutput::ConsoleNative
        {
            match ConsoleCapturingShader::new(&current_output_texture!(), capture_state.buffers()) {
                Ok(shader) => {
                    log::debug!("Adding video capture shader (console native output)");
                    shader_pipeline.push(Box::new(shader));
                }
                Err(abort_reason) => {
                    capture_state.abort(abort_reason);
                }
            }
        }

        // NTSC composite
        if renderer_config.preprocess_shader == PreprocessShader::NtscComposite
            && let Some(params) = options.composite_params
        {
            log::debug!("Adding NTSC composite shader");

            let variant = if options.emulate_nes_ntsc_output {
                NtscShaderVariant::NesPpu
            } else {
                NtscShaderVariant::Rgb
            };
            shader_pipeline.push(Box::new(NtscShader::create(
                device,
                shaders,
                &current_output_texture!(),
                params,
                renderer_config.ntsc_config,
                variant,
            )));
        }

        // Horizontal blur
        if let Some(blur_shader) = BlurShader::create_horizontal_blur(
            renderer_config.preprocess_shader,
            device,
            &current_output_texture!(),
            shaders,
        ) {
            log::debug!("Adding blur shader");
            shader_pipeline.push(Box::new(blur_shader));
        }

        // xBRZ upscaling
        if let Some(scale_factor) = renderer_config.preprocess_shader.xbrz_scale_factor()
            && let Some(xbrz_shader) = UpscaleShader::create_xbrz(
                device,
                shaders,
                &current_output_texture!(),
                scale_factor,
            )
        {
            log::debug!("Adding xBRZ shader");
            shader_pipeline.push(Box::new(xbrz_shader));
        }

        // MMPX upscaling
        if renderer_config.preprocess_shader == PreprocessShader::Mmpx
            && let Some(mmpx_shader) =
                UpscaleShader::create_mmpx(device, shaders, &current_output_texture!())
        {
            log::debug!("Adding MMPX shader");
            shader_pipeline.push(Box::new(mmpx_shader));
        }

        if renderer_config.preprocess_shader == PreprocessShader::MmpxEnhanced
            && let Some(mmpx_enhanced_shader) =
                UpscaleShader::create_mmpx_enhanced(device, shaders, &current_output_texture!())
        {
            log::debug!("Adding MMPX-Enhanced shader");
            shader_pipeline.push(Box::new(mmpx_enhanced_shader));
        }

        // Prescaling / Scanlines
        if let Some(prescale_shader) = PrescaleShader::create(
            renderer_config,
            frame_size,
            display_area,
            options.pixel_aspect_ratio,
            &current_output_texture!(),
            device,
            &limits,
            shaders,
        ) {
            log::debug!("Adding prescale/scanlines shader");
            shader_pipeline.push(Box::new(prescale_shader));
        }

        let render_input_texture = current_output_texture!();
        let render_input_view = render_input_texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(wgpu::TextureFormat::Rgba8UnormSrgb),
            usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
            ..wgpu::TextureViewDescriptor::default()
        });

        // Use multisampled rendering only when the final frame texture is at least twice as large
        // as the display area in at least 1 dimension; otherwise it's just a waste of compute
        let multisample = renderer_config.supersample_minification
            && (render_input_texture.width() > 2 * display_area.width
                || render_input_texture.height() > 2 * display_area.height);

        let multisample_output = multisample.then(|| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: "multisample_output_texture".into(),
                size: wgpu::Extent3d {
                    width: surface_config.width,
                    height: surface_config.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 4,
                dimension: wgpu::TextureDimension::D2,
                format: surface_config.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        });

        let render_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: "render_bind_group_layout".into(),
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

        let filter_mode = renderer_config.filter_mode.to_wgpu_filter_mode();
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: "sampler".into(),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: filter_mode,
            min_filter: if renderer_config.supersample_minification {
                wgpu::FilterMode::Linear
            } else {
                filter_mode
            },
            ..wgpu::SamplerDescriptor::default()
        });

        let render_bind_group = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: "render_bind_group".into(),
            layout: &render_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&render_input_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        }));

        let render_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: "render_pipeline_layout".into(),
                bind_group_layouts: &[Some(&render_bind_group_layout)],
                immediate_size: 0,
            });

        let render_pipeline = create_render_pipeline(
            device,
            shaders,
            &render_pipeline_layout,
            surface_config.format,
            multisample,
        );

        let vertex_buffer = create_render_vertex_buffer(
            device,
            &renderer_config,
            options,
            window_size,
            display_area,
        );

        let leds_present = !options.leds.is_empty();
        let led_pipeline =
            leds_present.then(|| LedPipeline::new(device, shaders, surface_config, multisample));

        // Video capture (emulator)
        // Fine to add to shader pipeline here because the capture shader's "output" texture is just its input
        if let Some(capture_state) = capture_state
            && capture_state.output() == RendererCaptureOutput::Emulator
        {
            log::debug!("Adding video capture shader (emulator output)");
            let shader = EmulatorCapturingShader::new(
                device,
                shaders,
                EmulatorCapturingShaderArgs {
                    input_texture: Arc::clone(&render_input_texture),
                    buffers: Arc::clone(capture_state.buffers()),
                    render_bind_group: Arc::clone(&render_bind_group),
                    render_pipeline_layout: &render_pipeline_layout,
                    frame_size,
                    config: &renderer_config,
                    options,
                    multisample,
                },
            );
            shader_pipeline.push(Box::new(shader));
        }

        Self {
            frame_size,
            display_area,
            rotation: renderer_config.frame_rotation,
            input_texture,
            shader_pipeline,
            vertex_buffer,
            render_bind_group,
            render_pipeline,
            led_pipeline,
            multisample_output,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface: &wgpu::Surface<'_>,
        frame_buffer: &[Color],
        options: RenderFrameOptions,
        #[cfg(feature = "ttf")] surface_config: &wgpu::SurfaceConfiguration,
        #[cfg(feature = "ttf")] modal_renderer: &mut ttf::ModalRenderer,
        frame_time_tracker: &mut FrameTimeTracker,
    ) -> Result<RenderResult, RendererError> {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.input_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(frame_buffer),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.frame_size.width * 4),
                rows_per_image: Some(self.frame_size.height),
            },
            self.input_texture.size(),
        );

        for shader in &mut self.shader_pipeline {
            shader.prepare(device, &options);
        }

        let mut encoder = device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: "encoder".into() });

        for shader in &mut self.shader_pipeline {
            shader.draw(&mut encoder);
        }

        let led_vertex_buffer = self
            .led_pipeline
            .as_mut()
            .map(|led_pipeline| led_pipeline.prepare(&options.leds, device));

        #[cfg(feature = "ttf")]
        let ttf_multisampled = match self.multisample_output {
            Some(_) => ttf::Multisampled::Yes,
            None => ttf::Multisampled::No,
        };

        #[cfg(feature = "ttf")]
        let modal_vertex_buffer = modal_renderer.prepare_modals(
            device,
            queue,
            ttf_multisampled,
            surface_config.width,
            surface_config.height,
        )?;

        let mut suboptimal_surface = false;
        let output = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture) => texture,
            wgpu::CurrentSurfaceTexture::Suboptimal(texture) => {
                suboptimal_surface = true;
                texture
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                return Err(RendererError::WgpuSurfaceTimeout);
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                return Err(RendererError::WgpuSurfaceOccluded);
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                log::warn!("Skipping frame because wgpu surface is outdated");
                return Ok(RenderResult::SuboptimalSurface);
            }
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Validation => {
                return Err(RendererError::WgpuSurfaceLost);
            }
        };

        let surface_output_view =
            output.texture.create_view(&wgpu::TextureViewDescriptor::default());

        let (output_view, resolve_target) = match &self.multisample_output {
            Some(multisample_output) => (
                multisample_output.create_view(&wgpu::TextureViewDescriptor::default()),
                Some(surface_output_view),
            ),
            None => (surface_output_view, None),
        };

        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: "surface_render_pass".into(),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &output_view,
                    depth_slice: None,
                    resolve_target: resolve_target.as_ref(),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..wgpu::RenderPassDescriptor::default()
            });

            render_pass.set_bind_group(0, &*self.render_bind_group, &[]);
            render_pass.set_pipeline(&self.render_pipeline);
            render_pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));

            render_pass.draw(0..VERTICES.len() as u32, 0..1);

            #[cfg(feature = "ttf")]
            if let Some(modal_vertex_buffer) = &modal_vertex_buffer {
                modal_renderer.render(ttf_multisampled, modal_vertex_buffer, &mut render_pass)?;
            }

            if let Some(led_pipeline) = &self.led_pipeline
                && let Some(led_vertex_buffer) = led_vertex_buffer
            {
                led_pipeline.draw(led_vertex_buffer, &mut render_pass);
            }
        }

        queue.submit(iter::once(encoder.finish()));

        frame_time_tracker.sync();
        queue.present(output);

        Ok(if suboptimal_surface { RenderResult::SuboptimalSurface } else { RenderResult::None })
    }
}

fn create_render_vertex_buffer(
    device: &wgpu::Device,
    renderer_config: &RendererConfig,
    options: &RenderFrameOptions,
    window_size: WindowSize,
    display_area: DisplayArea,
) -> wgpu::Buffer {
    let mut vertices = match options.pixel_aspect_ratio {
        Some(_) => compute_vertices(window_size.width, window_size.height, display_area),
        None => VERTICES.into(),
    };

    apply_frame_rotation(&mut vertices, renderer_config.frame_rotation);

    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: "vertex_buffer".into(),
        contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::VERTEX,
    })
}

fn compute_vertices(
    window_width: u32,
    window_height: u32,
    display_area: DisplayArea,
) -> Vec<Vertex> {
    log::info!(
        "Display area: width={}, height={}, left={}, top={}",
        display_area.width,
        display_area.height,
        display_area.x,
        display_area.y
    );

    VERTICES
        .into_iter()
        .map(|vertex| Vertex {
            position: [
                scale_vertex_position(
                    vertex.position[0],
                    window_width,
                    display_area.width,
                    display_area.x,
                ),
                scale_vertex_position(
                    vertex.position[1],
                    window_height,
                    display_area.height,
                    display_area.y,
                ),
            ],
            texture_coords: vertex.texture_coords,
        })
        .collect()
}

fn determine_display_area(
    WindowSize { width: window_width, height: window_height, pixel_density }: WindowSize,
    frame_size: FrameSize,
    pixel_aspect_ratio: Option<FiniteF64>,
    force_integer_height_scaling: bool,
) -> DisplayArea {
    let Some(pixel_aspect_ratio) = pixel_aspect_ratio else {
        return DisplayArea {
            width: window_width,
            height: window_height,
            x: 0,
            y: 0,
            pixel_density,
        };
    };

    let pixel_aspect_ratio: f64 = pixel_aspect_ratio.into();

    let frame_aspect_ratio = f64::from(frame_size.width) / f64::from(frame_size.height);
    let screen_aspect_ratio = pixel_aspect_ratio * frame_aspect_ratio;

    let screen_width =
        cmp::min(window_width, (f64::from(window_height) * screen_aspect_ratio).round() as u32);
    let screen_height =
        cmp::min(window_height, (f64::from(screen_width) / screen_aspect_ratio).round() as u32);

    // Apply integer height scaling
    let (screen_width, screen_height) =
        if force_integer_height_scaling && screen_height >= frame_size.height {
            let scale_factor = screen_height / frame_size.height;
            let scaled_height = scale_factor * frame_size.height;
            let scaled_width = (f64::from(scaled_height) * screen_aspect_ratio).round() as u32;
            (scaled_width, scaled_height)
        } else {
            (screen_width, screen_height)
        };

    let x = (window_width - screen_width) / 2;
    let y = (window_height - screen_height) / 2;

    DisplayArea { width: screen_width, height: screen_height, x, y, pixel_density }
}

fn scale_vertex_position(
    position: f32,
    window_dimension: u32,
    screen_dimension: u32,
    offset: u32,
) -> f32 {
    let position = if position.is_sign_positive() {
        f64::from(screen_dimension + offset) / f64::from(window_dimension) * 2.0 - 1.0
    } else {
        f64::from(offset) / f64::from(window_dimension) * 2.0 - 1.0
    };
    position as f32
}

fn apply_frame_rotation(vertices: &mut Vec<Vertex>, rotation: FrameRotation) {
    // Rotate frame by rotating the texture coordinates of each vertex
    for vertex in vertices {
        vertex.texture_coords = rotation.rotate_texture_coords(vertex.texture_coords);
    }
}

fn create_render_pipeline(
    device: &wgpu::Device,
    shaders: &Shaders,
    layout: &wgpu::PipelineLayout,
    surface_format: wgpu::TextureFormat,
    multisample: bool,
) -> wgpu::RenderPipeline {
    // If surface format is not sRGB-aware, fragment shader needs to perform gamma encoding
    // since the frame texture view is always sRGB-aware
    let encode_to_srgb = !surface_format.is_srgb();

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: "render_pipeline".into(),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &shaders.render,
            entry_point: None,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(Vertex::buffer_layout())],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: if multisample { 4 } else { 1 },
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        fragment: Some(wgpu::FragmentState {
            module: &shaders.render,
            entry_point: None,
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[("encode_to_srgb", encode_to_srgb.into())],
                ..wgpu::PipelineCompilationOptions::default()
            },
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[derive(Debug, Error)]
pub enum RendererError {
    #[error(
        "Frame buffer of len {buffer_len} is too small for specified frame size of {frame_width}x{frame_height}"
    )]
    FrameBufferTooSmall { frame_width: u32, frame_height: u32, buffer_len: usize },
    #[error("Invalid target fps value, must be finite and positive: {0}")]
    InvalidTargetFps(f64),
    #[error("Error creating surface from window: {0}")]
    WindowHandleError(#[from] HandleError),
    #[error("Error creating wgpu surface: {0}")]
    WgpuCreateSurface(#[from] wgpu::CreateSurfaceError),
    #[error(
        "surface size of {width}x{height} exceeds maximum supported size of {max_dimension}x{max_dimension}"
    )]
    WgpuSurfaceTooLarge { width: u32, height: u32, max_dimension: u32 },
    #[error("Error requesting wgpu device: {0}")]
    WgpuRequestDevice(#[from] wgpu::RequestDeviceError),
    #[error("Timeout obtaining wgpu surface texture")]
    WgpuSurfaceTimeout,
    #[error("wgpu surface is occluded")]
    WgpuSurfaceOccluded,
    #[error("wgpu surface was lost or failed validation")]
    WgpuSurfaceLost,
    #[error("Failed to obtain wgpu adapter")]
    WgpuRequestAdapter(#[from] wgpu::RequestAdapterError),
    #[error("wgpu surface with {backend:?} adapter supports no texture formats")]
    WgpuNoSupportedSurfaceFormats { backend: wgpu::Backend },
    #[error(
        "wgpu adapter does not support present mode {desired:?} (from VSync mode {vsync_mode:?}); supported modes are {available:?}"
    )]
    UnsupportedPresentMode {
        desired: wgpu::PresentMode,
        available: Vec<wgpu::PresentMode>,
        vsync_mode: VSyncMode,
    },
    #[cfg(feature = "ttf")]
    #[error("Error preparing text to render: {0}")]
    GlyphonPrepare(#[from] glyphon::PrepareError),
    #[cfg(feature = "ttf")]
    #[error("Error rendering text: {0}")]
    GlyphonRender(#[from] glyphon::RenderError),
}

struct Shaders {
    render: wgpu::ShaderModule,
    led: wgpu::ShaderModule,
    prescale: wgpu::ShaderModule,
    identity: wgpu::ShaderModule,
    hblur: wgpu::ShaderModule,
    frame_blend: wgpu::ShaderModule,
    gb_color: wgpu::ShaderModule,
    ntsc: wgpu::ShaderModule,
    xbrz: wgpu::ShaderModule,
    mmpx: wgpu::ShaderModule,
    mmpx_enhanced: wgpu::ShaderModule,
}

impl Shaders {
    fn create(device: &wgpu::Device) -> Self {
        let render = device.create_shader_module(wgpu::include_wgsl!("wgsl/render.wgsl"));
        let led = device.create_shader_module(wgpu::include_wgsl!("wgsl/led.wgsl"));
        let prescale = device.create_shader_module(wgpu::include_wgsl!("wgsl/prescale.wgsl"));
        let identity = device.create_shader_module(wgpu::include_wgsl!("wgsl/identity.wgsl"));
        let hblur = device.create_shader_module(wgpu::include_wgsl!("wgsl/hblur.wgsl"));
        let frame_blend = device.create_shader_module(wgpu::include_wgsl!("wgsl/frameblend.wgsl"));
        let gb_color = device.create_shader_module(wgpu::include_wgsl!("wgsl/gb_color.wgsl"));
        let ntsc = device.create_shader_module(wgpu::include_wgsl!("wgsl/ntsc.wgsl"));
        let xbrz = device.create_shader_module(wgpu::include_wgsl!("wgsl/xbrz.wgsl"));
        let mmpx = device.create_shader_module(wgpu::include_wgsl!("wgsl/mmpx.wgsl"));
        let mmpx_enhanced = device.create_shader_module(wgpu::include_wgsl!(concat!(
            env!("OUT_DIR"),
            "/mmpx_enhanced.wgsl"
        )));

        Self {
            render,
            led,
            prescale,
            identity,
            hblur,
            frame_blend,
            gb_color,
            ntsc,
            xbrz,
            mmpx,
            mmpx_enhanced,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PipelineKey {
    frame_size: FrameSize,
    options: RenderFrameOptionsHashable,
}

impl PipelineKey {
    fn new(frame_size: FrameSize, options: RenderFrameOptions) -> Self {
        Self { frame_size, options: options.to_hashable() }
    }
}

struct RenderingPipelines {
    pipelines: HashMap<PipelineKey, RenderingPipeline>,
    last_display_info: Option<DisplayInfo>,
}

impl RenderingPipelines {
    fn new() -> Self {
        Self { pipelines: HashMap::new(), last_display_info: None }
    }

    fn clear(&mut self) {
        self.pipelines.clear();
        self.last_display_info = None;
    }

    fn get_or_insert(
        &mut self,
        frame_size: FrameSize,
        frame_timing: FrameTiming,
        options: RenderFrameOptions,
        create_fn: impl FnOnce() -> RenderingPipeline,
    ) -> &mut RenderingPipeline {
        let pipeline = self
            .pipelines
            .entry(PipelineKey::new(frame_size, options.clone()))
            .or_insert_with(create_fn);

        self.last_display_info = Some(DisplayInfo {
            frame_size,
            display_area: pipeline.display_area,
            pixel_aspect_ratio: options.pixel_aspect_ratio,
            frame_timing,
            rotation: pipeline.rotation.into(),
        });

        pipeline
    }
}

#[derive(Debug, Clone)]
struct FrameTimeTracker {
    sync_enabled: bool,
    frame_time_nanos: u128,
}

impl FrameTimeTracker {
    fn new(sync_enabled: bool) -> Self {
        Self { sync_enabled, frame_time_nanos: timeutils::current_time_nanos() }
    }

    fn reset(&mut self) {
        self.frame_time_nanos = timeutils::current_time_nanos();
    }

    fn increment_frame_time(&mut self, duration: Duration) {
        self.frame_time_nanos += duration.as_nanos();
    }

    fn sync(&mut self) {
        if !self.sync_enabled {
            return;
        }

        let now = timeutils::sleep_until(self.frame_time_nanos);

        if now > self.frame_time_nanos && (now - self.frame_time_nanos) > (5 * 1_000_000_000 / 60) {
            // More than 5 frames behind at 60 FPS
            log::warn!("Frame time sync is too far behind; catching up frame time");
            self.frame_time_nanos = now;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
    pub pixel_density: f32,
}

trait PresentModeExt: Copy {
    fn always_supported(self) -> bool;
}

impl PresentModeExt for wgpu::PresentMode {
    fn always_supported(self) -> bool {
        // AutoVsync and AutoNoVsync present modes are guaranteed to always work due to fallback behavior
        matches!(self, Self::AutoVsync | Self::AutoNoVsync)
    }
}

pub struct WgpuRenderer<Window> {
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    surface_capabilities: wgpu::SurfaceCapabilities,
    device: wgpu::Device,
    queue: wgpu::Queue,
    shaders: Shaders,
    renderer_config: RendererConfig,
    pipelines: RenderingPipelines,
    #[cfg(feature = "ttf")]
    modal_renderer: ttf::ModalRenderer,
    frame_count: u64,
    speed_multiplier: u64,
    force_sync_off: bool,
    frame_time_tracker: FrameTimeTracker,
    capture_state: Option<CaptureState>,
    // SAFETY: The surface must not outlive the window it was created from, thus the window must be
    // declared after the surface
    window: Window,
    window_size: WindowSize,
}

impl<Window: HasDisplayHandle + HasWindowHandle> WgpuRenderer<Window> {
    /// Construct a wgpu renderer from the given window and config.
    ///
    /// # Errors
    ///
    /// This function will return any errors encountered while initializing wgpu.
    pub async fn new(
        window: Window,
        window_size: WindowSize,
        config: RendererConfig,
    ) -> Result<Self, RendererError> {
        let backends = config.wgpu_backend.to_wgpu();

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            backend_options: wgpu::BackendOptions {
                dx12: config::dx12_backend_options(),
                ..wgpu::BackendOptions::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });

        // SAFETY: The surface must not outlive the window it was created from
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::from_display_and_window(
                &window, &window,
            )?)
        }?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: config.wgpu_power_preference.to_wgpu(),
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await?;

        let adapter_info = adapter.get_info();
        log::info!(
            "Obtained wgpu adapter with backend {:?}: {}",
            adapter_info.backend,
            adapter_info.name
        );

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: "device".into(),
                required_features: wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES,
                required_limits: wgpu::Limits {
                    // Default texture dimension limit is 8K but basically every modern device
                    // supports 16K textures; use whatever the device supports
                    max_texture_dimension_2d: adapter.limits().max_texture_dimension_2d,
                    ..wgpu::Limits::default()
                },
                experimental_features: wgpu::ExperimentalFeatures::default(),
                memory_hints: wgpu::MemoryHints::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        let max_texture_dimension_2d = device.limits().max_texture_dimension_2d;
        if window_size.width > max_texture_dimension_2d
            || window_size.height > max_texture_dimension_2d
        {
            return Err(RendererError::WgpuSurfaceTooLarge {
                width: window_size.width,
                height: window_size.height,
                max_dimension: max_texture_dimension_2d,
            });
        }

        let surface_capabilities = surface.get_capabilities(&adapter);
        if surface_capabilities.formats.is_empty() {
            return Err(RendererError::WgpuNoSupportedSurfaceFormats {
                backend: adapter_info.backend,
            });
        }

        let present_mode = config.vsync_mode.to_wgpu_present_mode();
        if !present_mode.always_supported()
            && !surface_capabilities.present_modes.contains(&present_mode)
        {
            return Err(RendererError::UnsupportedPresentMode {
                desired: present_mode,
                available: surface_capabilities.present_modes.clone(),
                vsync_mode: config.vsync_mode,
            });
        }

        // On Windows, using the Vulkan backend with an AMD GPU can seemingly cause incorrect colors
        // when rendering to a surface with an sRGB-aware texture format; prefer non-sRGB-aware for
        // Windows+Vulkan
        //
        // Possibly related: https://github.com/gfx-rs/wgpu/issues/8354
        let prefer_srgb_format = cfg_select! {
            target_os = "windows" => adapter_info.backend != wgpu::Backend::Vulkan,
            _ => true,
        };

        let preferred_surface_formats = if prefer_srgb_format {
            PREFERRED_SURFACE_FORMATS_SRGB
        } else {
            PREFERRED_SURFACE_FORMATS_NON_SRGB
        };
        let surface_format = preferred_surface_formats
            .into_iter()
            .find(|&format| surface_capabilities.formats.contains(&format))
            .unwrap_or(surface_capabilities.formats[0]);

        log::info!("Configuring wgpu surface with texture format {surface_format:?}");

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: window_size.width,
            height: window_size.height,
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode: surface_capabilities.alpha_modes[0],
            view_formats: vec![],
        };
        surface.configure(&device, &surface_config);

        let shaders = Shaders::create(&device);

        #[cfg(feature = "ttf")]
        let modal_renderer = ttf::ModalRenderer::new(&device, &queue, surface_format);

        Ok(Self {
            surface,
            surface_config,
            surface_capabilities,
            device,
            queue,
            shaders,
            renderer_config: config,
            pipelines: RenderingPipelines::new(),
            #[cfg(feature = "ttf")]
            modal_renderer,
            frame_count: 0,
            speed_multiplier: 1,
            force_sync_off: false,
            frame_time_tracker: FrameTimeTracker::new(config.frame_time_sync),
            capture_state: None,
            window,
            window_size,
        })
    }
}

impl<Window> WgpuRenderer<Window> {
    pub fn reload_config(&mut self, mut config: RendererConfig) {
        let prev_surface_config = self.surface_config.clone();

        let present_mode = config.vsync_mode.to_wgpu_present_mode();
        if present_mode.always_supported()
            || self.surface_capabilities.present_modes.contains(&present_mode)
        {
            self.surface_config.present_mode = present_mode;
        } else {
            log::error!(
                "wgpu adapter does not support requested present mode '{present_mode:?}' for VSync mode '{:?}'; leaving VSync mode set to '{:?}'",
                config.vsync_mode,
                self.renderer_config.vsync_mode
            );
            config.vsync_mode = self.renderer_config.vsync_mode;
        }

        if !self.frame_time_tracker.sync_enabled && config.frame_time_sync {
            // Reset last frame time if frame time sync was just enabled
            self.frame_time_tracker.reset();
        }
        self.frame_time_tracker.sync_enabled = config.frame_time_sync && !self.force_sync_off;

        self.renderer_config = config;

        // Firefox Nightly on Linux crashes if Surface::configure() is called with an unchanged config
        if prev_surface_config != self.surface_config {
            self.surface.configure(&self.device, &self.surface_config);
        }

        // Force render pipeline to be recreated on the next render_frame() call
        self.pipelines.clear();
    }

    pub fn set_force_sync_off(&mut self, force_sync_off: bool) {
        let prev_force_sync_off = self.force_sync_off;
        self.force_sync_off = force_sync_off;

        if prev_force_sync_off != force_sync_off
            && self.renderer_config.vsync_mode == VSyncMode::Enabled
        {
            let desired_present_mode = if force_sync_off {
                VSyncMode::Disabled.to_wgpu_present_mode()
            } else {
                self.renderer_config.vsync_mode.to_wgpu_present_mode()
            };
            log::debug!("Changing wgpu present mode to {desired_present_mode:?}");

            if desired_present_mode.always_supported()
                || self.surface_capabilities.present_modes.contains(&desired_present_mode)
            {
                self.surface.configure(
                    &self.device,
                    &wgpu::SurfaceConfiguration {
                        present_mode: desired_present_mode,
                        ..self.surface_config.clone()
                    },
                );
            }
        }

        self.frame_time_tracker.sync_enabled =
            self.renderer_config.frame_time_sync && !force_sync_off;
    }

    /// Call when the window is resized.
    ///
    /// # Errors
    ///
    /// Returns an error if the window size exceeds the maximum allowed size in either dimension.
    /// This is guaranteed to be at least 8192x8192, and in practice is 16384x16384 on most modern
    /// platforms.
    pub fn handle_resize(&mut self, size: WindowSize) -> Result<(), RendererError> {
        if self.window_size == size {
            // No change
            return Ok(());
        }

        let max_texture_dimension_2d = self.device.limits().max_texture_dimension_2d;
        if size.width > max_texture_dimension_2d || size.height > max_texture_dimension_2d {
            return Err(RendererError::WgpuSurfaceTooLarge {
                width: size.width,
                height: size.height,
                max_dimension: max_texture_dimension_2d,
            });
        }

        self.window_size = size;

        self.surface_config.width = size.width;
        self.surface_config.height = size.height;
        self.surface.configure(&self.device, &self.surface_config);

        // Force render pipeline to be recreated on the next render_frame() call
        self.pipelines.clear();

        Ok(())
    }

    /// Obtain a shared reference to the window.
    pub fn window(&self) -> &Window {
        &self.window
    }

    /// Obtain a mutable reference to the window.
    ///
    /// # Safety
    ///
    /// You must not reassign the window. You can freely mutate it and call any methods
    /// that require `&mut self`, but you must not do anything that will deallocate the existing
    /// window.
    pub unsafe fn window_mut(&mut self) -> &mut Window {
        &mut self.window
    }

    /// Set the speed multiplier. For a multiplier of N, only 1 out of every N frames will be rendered.
    ///
    /// # Panics
    ///
    /// This method will panic if `speed_multiplier` is 0.
    pub fn set_speed_multiplier(&mut self, speed_multiplier: u64) {
        assert_ne!(speed_multiplier, 0, "speed multiplier must be non-zero");
        self.speed_multiplier = speed_multiplier;
    }

    pub fn config(&self) -> &RendererConfig {
        &self.renderer_config
    }

    #[must_use]
    pub fn max_texture_dimension_2d(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    /// Obtain the last rendered frame size and the current display area within the window.
    ///
    /// May return None if rendering config was just changed or initialized and a frame has not yet been rendered with
    /// the new config.
    #[must_use]
    pub fn current_display_info(&self) -> Option<DisplayInfo> {
        self.pipelines.last_display_info
    }

    #[must_use]
    pub fn capture_frame_info(
        &self,
        capture_output: RendererCaptureOutput,
    ) -> Option<CaptureFrameInfo> {
        let display_info = self.current_display_info()?;

        Some(match capture_output {
            RendererCaptureOutput::ConsoleNative => CaptureFrameInfo {
                size: (display_info.frame_size.width, display_info.frame_size.height),
                pixel_aspect_ratio: display_info.pixel_aspect_ratio,
                fps: display_info.frame_timing.average_fps,
            },
            RendererCaptureOutput::Emulator => CaptureFrameInfo {
                size: (self.window_size.width, self.window_size.height),
                pixel_aspect_ratio: None,
                fps: display_info.frame_timing.average_fps,
            },
        })
    }

    pub fn reset_interframe_state(&mut self) {
        for pipeline in self.pipelines.pipelines.values_mut() {
            for shader in &mut pipeline.shader_pipeline {
                shader.reset_interframe_state();
            }
        }
    }

    #[cfg(feature = "ttf")]
    pub fn add_modal(&mut self, text: String, duration: std::time::Duration) {
        self.add_or_update_modal(None, text, duration);
    }

    #[cfg(feature = "ttf")]
    pub fn add_or_update_modal(
        &mut self,
        id: Option<Cow<'static, str>>,
        text: String,
        duration: std::time::Duration,
    ) {
        self.modal_renderer.add_or_update_modal(id, text, duration);
    }

    pub fn reload(&mut self) {
        self.reload_config(self.renderer_config);
    }

    pub fn start_capture(&mut self, capture_output: RendererCaptureOutput) {
        let Some(display_info) = self.pipelines.last_display_info else {
            // TODO ???
            return;
        };

        self.capture_state = Some(CaptureState::create(
            &self.device,
            capture_output,
            display_info.frame_size,
            self.window_size,
        ));

        // Need to recreate pipelines with capturing
        self.pipelines.clear();
    }

    /// End video capture; does nothing if capture is not active
    pub fn end_capture(&mut self) {
        if self.capture_state.take().is_some() {
            // Need to recreate pipelines without capturing
            self.pipelines.clear();
        }
    }

    /// Consume and read a captured video frame.
    ///
    /// If a frame is captured or capturing, will invoke the callback with the frame data and
    /// return `Ok(())`. Otherwise returns an error.
    ///
    /// If a frame is capturing but not ready yet, will block until it is ready.
    ///
    /// # Errors
    ///
    /// Returns an error if no frame is captured/capturing, video capture is not running, or if
    /// video capture was aborted due to a resolution or frame rate change.
    pub fn read_captured_frame(
        &mut self,
        callback: &mut impl ReadCapturedFrameCallback,
    ) -> Result<(), ReadCapturedFrameError> {
        let Some(capture_state) = &self.capture_state else {
            return Err(ReadCapturedFrameError::NotCapturing);
        };

        if let Some(abort_reason) = capture_state.aborted() {
            self.end_capture();
            return Err(ReadCapturedFrameError::CaptureAborted(abort_reason));
        }

        capture_state.read_captured_frame(&self.device, callback)
    }
}

impl<Window> Renderer for WgpuRenderer<Window> {
    type Err = RendererError;

    fn render_frame(
        &mut self,
        frame_buffer: &[Color],
        frame_size: FrameSize,
        frame_timing: FrameTiming,
        options: RenderFrameOptions,
    ) -> Result<(), Self::Err> {
        if frame_size.len() > frame_buffer.len() as u32 {
            return Err(RendererError::FrameBufferTooSmall {
                frame_width: frame_size.width,
                frame_height: frame_size.height,
                buffer_len: frame_buffer.len(),
            });
        }

        let target_fps = frame_timing.average_fps;
        if !target_fps.is_finite() || target_fps <= 0.0 {
            return Err(RendererError::InvalidTargetFps(target_fps));
        }

        self.frame_count += 1;
        if !self.frame_count.is_multiple_of(self.speed_multiplier) {
            return Ok(());
        }

        let frame_duration = frame_timing.duration();
        self.frame_time_tracker.increment_frame_time(frame_duration);

        if let Some(capture_state) = &mut self.capture_state {
            capture_state.reset_capturing_state(&self.device);

            if let Some(display_info) = self.pipelines.last_display_info
                && (display_info.frame_timing.average_fps - target_fps).abs() > 1e-3
            {
                capture_state.abort(CaptureAbortReason::FrameRateChanged {
                    from: display_info.frame_timing.average_fps,
                    to: target_fps,
                });
            }
        }

        let pipeline = self.pipelines.get_or_insert(frame_size, frame_timing, options.clone(), || {
            log::info!(
                "Creating render pipeline for frame size {frame_size:?} and pixel aspect ratio {}",
                pixel_aspect_ratio_display(options.pixel_aspect_ratio)
            );

            RenderingPipeline::create(
                &self.device,
                &self.shaders,
                self.window_size,
                frame_size,
                &options,
                &self.surface_config,
                self.renderer_config,
                self.capture_state.as_mut(),
            )
        });

        match pipeline.render(
            &self.device,
            &self.queue,
            &self.surface,
            frame_buffer,
            options,
            #[cfg(feature = "ttf")]
            &self.surface_config,
            #[cfg(feature = "ttf")]
            &mut self.modal_renderer,
            &mut self.frame_time_tracker,
        ) {
            Ok(RenderResult::None) => {}
            Ok(RenderResult::SuboptimalSurface) => {
                log::debug!("Reconfiguring surface because graphics API reported it as suboptimal");
                self.surface.configure(&self.device, &self.surface_config);
            }
            Err(RendererError::WgpuSurfaceTimeout) => {
                log::warn!("Skipping frame because wgpu surface timed out");
                self.surface.configure(&self.device, &self.surface_config);
            }
            Err(RendererError::WgpuSurfaceOccluded) => {
                log::debug!("Skipping frame because surface is occluded");
            }
            Err(err) => return Err(err),
        }

        if let Some(capture_state) = &self.capture_state {
            capture_state.map_buffer_async();
        }

        Ok(())
    }
}

fn pixel_aspect_ratio_display(par: Option<FiniteF64>) -> Cow<'static, str> {
    par.map_or("None".into(), |par| par.to_string().into())
}
