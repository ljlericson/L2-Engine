struct Globals {
    view_projection: mat4x4f,
    // Unit vector pointing towards the sun.
    to_sun: vec3f,
    sun_color: vec3f,
    ambient: vec3f,
}

@group(0) @binding(0) var<uniform> globals: Globals;

struct VertexInput {
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    // Per instance.
    @location(2) model_0: vec4f,
    @location(3) model_1: vec4f,
    @location(4) model_2: vec4f,
    @location(5) model_3: vec4f,
    @location(6) normal_0: vec3f,
    @location(7) normal_1: vec3f,
    @location(8) normal_2: vec3f,
    @location(9) color: vec3f,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4f,
    @location(0) normal: vec3f,
    @location(1) color: vec3f,
}

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    let model = mat4x4f(in.model_0, in.model_1, in.model_2, in.model_3);
    let normal_matrix = mat3x3f(in.normal_0, in.normal_1, in.normal_2);

    var out: VertexOutput;
    out.clip_position = globals.view_projection * model * vec4f(in.position, 1.0);
    out.normal = normal_matrix * in.normal;
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4f {
    let diffuse = max(dot(normalize(in.normal), globals.to_sun), 0.0);
    let light = globals.ambient + globals.sun_color * diffuse;
    return vec4f(in.color * light, 1.0);
}
