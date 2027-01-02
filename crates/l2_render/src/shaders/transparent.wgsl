// Draws what can be seen through. Such surfaces are drawn one after the other, starting with
// the farthest.

// The scene so far, without the edges being smoothed. Alpha is 1 / distance along the view.
// Smaller mips are blurred.
@group(3) @binding(0) var behind: texture_2d<f32>;
// How far away the surface of liquids is, or 0 where there are none.
@group(3) @binding(1) var liquid_front: texture_2d<f32>;

struct TransparentOutput {
    @invariant @builtin(position) clip_position: vec4f,
    @location(0) world_position: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
    // In meters.
    @location(3) @interpolate(flat) thickness: f32,
    @location(4) @interpolate(flat) material: u32,
}

@vertex
fn vs_transparent(in: VertexInput) -> TransparentOutput {
    let surface = transform_vertex(in);
    let scale = vec3f(length(in.model_0), length(in.model_1), length(in.model_2));
    var out: TransparentOutput;
    out.clip_position = surface.clip_position;
    out.world_position = surface.world_position;
    out.normal = surface.normal;
    out.uv = surface.uv;
    out.material = surface.material;
    // The way through a pane is as long as the pane is thin.
    out.thickness = min(scale.x, min(scale.y, scale.z));
    return out;
}

// This also chooses the material.
fn look_through(in: TransparentOutput, front_facing: bool) -> Look {
    material = materials[in.material];
    var surface: VertexOutput;
    surface.clip_position = in.clip_position;
    surface.world_position = in.world_position;
    surface.normal = in.normal;
    surface.uv = in.uv;
    surface.material = in.material;
    return look_at(surface, front_facing);
}

// The distance along the view.
fn distance_of(in: TransparentOutput) -> f32 {
    return frame.camera_forward.w / in.clip_position.z;
}

fn is_hidden(look: Look, in: TransparentOutput) -> bool {
    // Liquids are already in the picture, together with what is behind them.
    let liquid = textureLoad(liquid_front, vec2i(in.clip_position.xy), 0).r;
    return look.color.a < material.alpha_cutoff || (liquid > 0.0 && liquid < distance_of(in));
}

// How much of the surface is there.
fn cover(look: Look) -> f32 {
    return select(1.0, saturate(look.color.a), material.blend > 0.0);
}

fn shade_in_front(look: Look, in: TransparentOutput) -> Shaded {
    // Nothing is known about what blocks the sky here, only behind it.
    return shade(look, in.world_position, in.clip_position.xy, look.baked_occlusion);
}

// Without transmission, one pass is enough.
@fragment
fn fs_blend(in: TransparentOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4f {
    let look = look_through(in, front_facing);
    if is_hidden(look, in) {
        discard;
    }
    let light = shade_in_front(look, in).light;
    return vec4f(in_fog(light, fog_at(in.world_position)), 1.0) * cover(look);
}

// How much of what is behind clear glass comes through.
fn through_clear(look: Look, in: TransparentOutput) -> vec3f {
    let to_camera = normalize(frame.camera_position.xyz - in.world_position);
    let n_dot_v = clamp(dot(look.normal, to_camera), 1e-3, 1.0);
    return light_through(vec4f(look.color.rgb, cover(look)), n_dot_v);
}

// Clear glass is drawn twice: it first multiplies what is behind it with this,
@fragment
fn fs_through(in: TransparentOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4f {
    let look = look_through(in, front_facing);
    if is_hidden(look, in) {
        discard;
    }
    return vec4f(through_clear(look, in), 1.0);
}

// and then adds this.
@fragment
fn fs_added(in: TransparentOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4f {
    let look = look_through(in, front_facing);
    if is_hidden(look, in) {
        discard;
    }
    let light = shade_in_front(look, in).light * cover(look);
    let fog = fog_at(in.world_position);
    // The fog in front of the glass was multiplied as well, so this adds what it lost.
    let lost = frame.fog_color.rgb * fog * (1.0 - through_clear(look, in));
    return vec4f(light * (1.0 - fog) + lost, 0.0);
}

// Where a point is in the picture.
fn uv_of(position: vec3f) -> vec2f {
    let clip = frame.view_projection * vec4f(position, 1.0);
    return clip.xy / clip.w * vec2f(0.5, -0.5) + 0.5;
}

// What comes through glass that bends or scatters light.
fn seen_through(look: Look, in: TransparentOutput) -> vec3f {
    let size = vec2f(textureDimensions(behind));
    let distance = distance_of(in);
    var uv = in.clip_position.xy / size;
    let thickness = material.thickness * in.thickness;
    if thickness > 0.0 {
        let view = normalize(in.world_position - frame.camera_position.xyz);
        let ray = refract(view, look.normal, 1.0 / max(material.refractive_index, 1.0));
        let bent = uv_of(in.world_position + ray * thickness);
        // Things in front of the glass are in the picture, too.
        let there = textureLoad(behind, vec2i(clamp(bent, vec2f(0.0), vec2f(0.9999)) * size), 0).a;
        if there * distance < 1.0 {
            uv = bent;
        }
    }

    // The tangent of the angle by which light is scattered.
    let scatter = 0.9 * look.roughness * look.roughness
        * saturate(2.0 * material.refractive_index - 2.0);
    // The radius of the blur for things that are infinitely far away, in pixels.
    let widest = scatter / (2.0 * frame.camera_up.w) * size.y;
    if widest < 0.5 {
        return textureSampleLevel(behind, linear_sampler, uv, 0.0).rgb;
    }
    // What touches the glass stays sharp, so each sample only spreads as far as its distance
    // allows. This is how depth of field works, too.
    let nearness = textureSampleLevel(behind, linear_sampler, uv, log2(widest)).a;
    let reach = max(widest * saturate(1.0 - distance * nearness), 0.5);
    let own_nearness = textureSampleLevel(behind, linear_sampler, uv, 0.0).a;
    let own_reach = clamp(widest * (1.0 - distance * own_nearness), 0.5, reach);
    let own = textureSampleLevel(behind, linear_sampler, uv, max(log2(own_reach * 0.5), 0.0)).rgb;
    var total = 1.0 / (own_reach * own_reach);
    var sum = own * total;
    const BLUR_SAMPLES = 16u;
    let level = max(log2(reach * 0.5), 0.0);
    let noise = pixel_noise(in.clip_position.xy);
    for (var i = 0u; i < BLUR_SAMPLES; i++) {
        let offset = disk_sample(i, BLUR_SAMPLES, noise) * reach;
        let sample = textureSampleLevel(behind, linear_sampler, uv + offset / size, level);
        let sample_reach = clamp(widest * (1.0 - distance * sample.a), 0.5, reach);
        // Fades out, so that no edge is visible.
        let weight = saturate(sample_reach - length(offset) + 1.0) / (sample_reach * sample_reach);
        sum += sample.rgb * weight;
        total += weight;
    }
    return sum / total;
}

// Replaces what is behind it by a changed version.
@fragment
fn fs_refract(in: TransparentOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4f {
    let look = look_through(in, front_facing);
    if is_hidden(look, in) {
        discard;
    }
    let shaded = shade_in_front(look, in);
    let fog = fog_at(in.world_position);
    let light = in_fog_with_hole(shaded.light, shaded.through, seen_through(look, in), fog);
    return vec4f(min(light, vec3f(1000.0)), 1.0) * cover(look);
}

// For the map of what sunlight becomes. Colors are multiplied, and only the lowest alpha is
// kept.
@fragment
fn fs_sun_tint(in: VertexOutput) -> @location(0) vec4f {
    material = materials[in.material];
    let color = base_color(in.uv);
    let facing = dot(normalize(in.normal), frame.to_sun.xyz);
    // Light that enters a pane has to leave it again, but should only be counted once.
    if color.a < material.alpha_cutoff || (facing < 0.0 && material.double_sided == 0.0) {
        discard;
    }
    return vec4f(light_through(color, abs(facing)), in.clip_position.z);
}
