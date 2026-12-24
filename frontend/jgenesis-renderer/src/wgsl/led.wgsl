struct Vertex {
    @location(0) position: vec2f,
    @location(1) local_pos: vec2f,
    @location(2) color: vec4f,
}

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) local_pos: vec2f,
    @location(1) color: vec4f,
}

@vertex
fn vs_main(input: Vertex) -> VertexOutput {
    return VertexOutput(vec4f(input.position, 0.0, 1.0), input.local_pos, input.color);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4f {
    let distance_from_center = length(input.local_pos);
    let edge_alpha = 1.0 - smoothstep(0.88, 1.0, distance_from_center);
    if edge_alpha <= 0.001 {
        discard;
    }
    return vec4f(input.color.rgb, input.color.a * edge_alpha);
}
