use crate::renderer::WindowSize;
use jgenesis_common::frontend::SegaCdLedState;

const LED_VERTEX_COUNT: usize = 2 * 6;
const LED_RADIUS: f32 = 6.0;
const LED_GAP: f32 = 8.0;
const LED_MARGIN: f32 = 14.0;

// Colors are linear RGB and get converted to the surface color space by the GPU
const LED_GREEN_ON: [f32; 4] = [0.08, 0.85, 0.20, 1.0];
const LED_GREEN_OFF: [f32; 4] = [0.02, 0.12, 0.04, 0.55];
const LED_RED_ON: [f32; 4] = [0.90, 0.06, 0.06, 1.0];
const LED_RED_OFF: [f32; 4] = [0.14, 0.02, 0.02, 0.55];

const MULTISAMPLE_STATE: wgpu::MultisampleState =
    wgpu::MultisampleState { count: 4, mask: !0, alpha_to_coverage_enabled: false };

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct LedVertex {
    position: [f32; 2],
    local_pos: [f32; 2],
    color: [f32; 4],
}

impl LedVertex {
    const EMPTY: Self = Self { position: [0.0; 2], local_pos: [0.0; 2], color: [0.0; 4] };

    const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4];

    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: size_of::<Self>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &Self::ATTRIBUTES,
    };
}

pub(crate) struct LedRenderer {
    pipeline: wgpu::RenderPipeline,
    pipeline_multisample: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
}

impl LedRenderer {
    pub fn new(device: &wgpu::Device, surface_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("wgsl/led.wgsl"));

        let pipeline_descriptor = wgpu::RenderPipelineDescriptor {
            label: Some("sega_cd_led_pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(LedVertex::LAYOUT)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        };

        let pipeline = device.create_render_pipeline(&pipeline_descriptor);
        let pipeline_multisample = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sega_cd_led_pipeline_multisample"),
            multisample: MULTISAMPLE_STATE,
            ..pipeline_descriptor
        });

        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sega_cd_led_vertex_buffer"),
            size: (LED_VERTEX_COUNT * size_of::<LedVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self { pipeline, pipeline_multisample, vertex_buffer }
    }

    pub fn prepare(&self, queue: &wgpu::Queue, window_size: WindowSize, state: SegaCdLedState) {
        let vertices = led_vertices(
            window_size.width as f32,
            window_size.height as f32,
            window_size.pixel_density,
            state,
        );
        queue.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
    }

    pub fn render<'rpass>(
        &'rpass self,
        multisampled: bool,
        render_pass: &mut wgpu::RenderPass<'rpass>,
    ) {
        render_pass.set_pipeline(if multisampled {
            &self.pipeline_multisample
        } else {
            &self.pipeline
        });
        render_pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        render_pass.draw(0..LED_VERTEX_COUNT as u32, 0..1);
    }
}

fn led_vertices(
    width: f32,
    height: f32,
    pixel_density: f32,
    state: SegaCdLedState,
) -> [LedVertex; LED_VERTEX_COUNT] {
    let width = width.max(1.0);
    let height = height.max(1.0);
    let density = if pixel_density.is_finite() { pixel_density.clamp(0.5, 8.0) } else { 1.0 };
    let min_dimension = width.min(height);

    let radius = (LED_RADIUS * density).min(min_dimension * 0.08);
    let margin = (LED_MARGIN * density).min(min_dimension * 0.12).max(radius * 0.5);
    let gap = (LED_GAP * density).min(radius * 2.0);

    let green_center_x = margin + radius;
    let red_center_x = green_center_x + 2.0 * radius + gap;
    let center_y = height - margin - radius;

    let mut vertices = [LedVertex::EMPTY; LED_VERTEX_COUNT];
    let leds = [
        (green_center_x, if state.green { LED_GREEN_ON } else { LED_GREEN_OFF }),
        (red_center_x, if state.red { LED_RED_ON } else { LED_RED_OFF }),
    ];

    let corners: [(f32, f32); 6] =
        [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)];

    for (led_index, (center_x, color)) in leds.into_iter().enumerate() {
        let base_index = led_index * 6;
        for (corner_index, (local_x, local_y)) in corners.into_iter().enumerate() {
            let x = center_x + local_x * radius;
            let y = center_y + local_y * radius;
            vertices[base_index + corner_index] = LedVertex {
                position: [2.0 * x / width - 1.0, 1.0 - 2.0 * y / height],
                local_pos: [local_x, local_y],
                color,
            };
        }
    }

    vertices
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_color_eq(actual: [f32; 4], expected: [f32; 4]) {
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-6, "expected {expected}, got {actual}");
        }
    }

    #[test]
    fn vertex_colors_reflect_led_state() {
        let vertices = led_vertices(640.0, 480.0, 1.0, SegaCdLedState { green: true, red: false });
        for vertex in &vertices[..6] {
            assert_color_eq(vertex.color, LED_GREEN_ON);
        }
        for vertex in &vertices[6..] {
            assert_color_eq(vertex.color, LED_RED_OFF);
        }

        let vertices = led_vertices(640.0, 480.0, 1.0, SegaCdLedState { green: false, red: true });
        for vertex in &vertices[..6] {
            assert_color_eq(vertex.color, LED_GREEN_OFF);
        }
        for vertex in &vertices[6..] {
            assert_color_eq(vertex.color, LED_RED_ON);
        }
    }

    #[test]
    fn vertices_stay_within_viewport() {
        for (width, height, density) in
            [(640.0, 480.0, 1.0), (1920.0, 1080.0, 2.0), (16.0, 16.0, 1.0), (1.0, 1.0, 1.0)]
        {
            let vertices =
                led_vertices(width, height, density, SegaCdLedState { green: true, red: true });
            for vertex in vertices {
                assert!(vertex.position[0].is_finite());
                assert!(vertex.position[1].is_finite());
                assert!((-1.0..=1.0).contains(&vertex.position[0]));
                assert!((-1.0..=1.0).contains(&vertex.position[1]));
                assert!((vertex.local_pos[0].abs() - 1.0).abs() < 1e-6);
                assert!((vertex.local_pos[1].abs() - 1.0).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn red_led_is_to_the_right_of_green_led() {
        let vertices = led_vertices(640.0, 480.0, 1.0, SegaCdLedState { green: true, red: true });
        let green_max_x =
            vertices[..6].iter().map(|vertex| vertex.position[0]).fold(f32::NEG_INFINITY, f32::max);
        let red_min_x =
            vertices[6..].iter().map(|vertex| vertex.position[0]).fold(f32::INFINITY, f32::min);

        assert!(green_max_x < red_min_x);
    }

    #[test]
    fn pixel_density_scales_led_size() {
        let green_width = |density| {
            let vertices =
                led_vertices(1600.0, 1200.0, density, SegaCdLedState { green: true, red: false });
            let min_x =
                vertices[..6].iter().map(|vertex| vertex.position[0]).fold(f32::INFINITY, f32::min);
            let max_x = vertices[..6]
                .iter()
                .map(|vertex| vertex.position[0])
                .fold(f32::NEG_INFINITY, f32::max);
            max_x - min_x
        };

        let single_density_width = green_width(1.0);
        let double_density_width = green_width(2.0);
        let ratio = double_density_width / single_density_width;
        assert!((ratio - 2.0).abs() < 1e-4, "expected 2x width, got {ratio}x");
    }
}
