use crate::renderer::Shaders;
use bytemuck::{Pod, Zeroable};
use jgenesis_common::frontend::Color;
use wgpu::util::DeviceExt;

// Offset in pixels from bottom-left corner
const FIRST_POSITION: [u32; 2] = [13, 13];

const LED_WIDTH: u32 = 9;
const LED_HEIGHT: u32 = 11;
const LED_SPACING: u32 = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy, Zeroable, Pod)]
struct LedVertex {
    position: [f32; 2],
    color: Color,
}

impl LedVertex {
    const ATTRIBUTES: &[wgpu::VertexAttribute] =
        &wgpu::vertex_attr_array![0 => Float32x2, 1 => Unorm8x4];

    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: size_of::<LedVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: Self::ATTRIBUTES,
    };
}

pub struct LedPipeline {
    surface_size: [u32; 2],
    vertex_buffer: Vec<LedVertex>,
    pipeline: wgpu::RenderPipeline,
}

impl LedPipeline {
    pub fn new(
        device: &wgpu::Device,
        shaders: &Shaders,
        surface_config: &wgpu::SurfaceConfiguration,
        multisample: bool,
    ) -> Self {
        log::debug!("Creating LED render pipeline");

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: "led_render_pipeline".into(),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shaders.led,
                entry_point: None,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(LedVertex::LAYOUT)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: if multisample { 4 } else { 1 },
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shaders.led,
                entry_point: None,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_config.format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        Self {
            surface_size: [surface_config.width, surface_config.height],
            vertex_buffer: Vec::with_capacity(2 * 6),
            pipeline,
        }
    }

    pub fn prepare(&mut self, leds: &[Color], device: &wgpu::Device) -> wgpu::Buffer {
        let mut position = FIRST_POSITION;

        self.vertex_buffer.clear();
        for &led_color in leds {
            self.vertex_buffer.extend(vertices(position, self.surface_size, led_color));
            position[0] += LED_WIDTH + LED_SPACING;
        }

        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: "led_vertex_buffer".into(),
            contents: bytemuck::cast_slice(&self.vertex_buffer),
            usage: wgpu::BufferUsages::VERTEX,
        })
    }

    pub fn draw<'rpass>(
        &'rpass self,
        vertex_buffer: wgpu::Buffer,
        render_pass: &mut wgpu::RenderPass<'rpass>,
    ) {
        render_pass.set_vertex_buffer(0, vertex_buffer.slice(..));
        render_pass.set_pipeline(&self.pipeline);

        render_pass.draw(0..self.vertex_buffer.len() as u32, 0..1);
    }
}

fn vertices(position: [u32; 2], surface_size: [u32; 2], color: Color) -> [LedVertex; 6] {
    let half_size = surface_size.map(|dimension| 0.5 * f64::from(dimension));

    let normalize = |position: [u32; 2]| {
        let x = (f64::from(position[0]) - half_size[0]) / half_size[0];
        let y = -(f64::from(position[1]) - half_size[1]) / half_size[1];
        [x as f32, y as f32]
    };

    let bottom_left = [position[0], surface_size[1].saturating_sub(position[1])];
    let bottom_right = [bottom_left[0] + LED_WIDTH, bottom_left[1]];
    let top_left = [bottom_left[0], bottom_left[1].saturating_sub(LED_HEIGHT)];
    let top_right = [bottom_right[0], top_left[1]];

    let bottom_left = normalize(bottom_left);
    let bottom_right = normalize(bottom_right);
    let top_left = normalize(top_left);
    let top_right = normalize(top_right);

    [
        LedVertex { position: bottom_left, color },
        LedVertex { position: bottom_right, color },
        LedVertex { position: top_left, color },
        LedVertex { position: top_left, color },
        LedVertex { position: bottom_right, color },
        LedVertex { position: top_right, color },
    ]
}
