// Draws particles on top of the scene.

@group(1) @binding(0) var<storage, read> particles: array<Particle>;
@group(1) @binding(1) var depth_texture: texture_depth_multisampled_2d;
// The depth of the first glass in each pixel.
@group(1) @binding(2) var glass_texture: texture_depth_multisampled_2d;

// 0: draw everything, 1: only what is behind glass, 2: only what is not.
override SIDE: u32 = 0;

struct ParticleOutput {
    @builtin(position) clip_position: vec4f,
    // From -1 to 1.
    @location(0) uv: vec2f,
    // Light that arrives from the sky and from lamps.
    @location(1) @interpolate(flat) light: vec3f,
    @location(2) @interpolate(flat) sunlight: vec3f,
    @location(3) @interpolate(flat) color: vec4f,
    @location(4) @interpolate(flat) glow: vec3f,
    @location(5) @interpolate(flat) look: u32,
    // x: seed, y: fraction of its life, z: distance from the camera, w: size.
    @location(6) @interpolate(flat) state: vec4f,
    // The axes of the quad in the world.
    @location(7) @interpolate(flat) right: vec3f,
    @location(8) @interpolate(flat) up: vec3f,
    // How much longer than wide it is.
    @location(9) @interpolate(flat) stretch: f32,
    @location(10) fog: f32,
}

@vertex
fn vs_particle(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) index: u32,
) -> ParticleOutput {
    var out: ParticleOutput;
    let particle = particles[index];
    let life = particle.age / max(particle.lifetime, 1e-6);
    let offset = particle.position - frame.camera_position.xyz;
    let distance = dot(offset, frame.camera_forward.xyz);
    if life >= 1.0 || distance < frame.camera_forward.w {
        out.clip_position = vec4f(0.0, 0.0, 2.0, 1.0);
        return out;
    }
    // Smoke grows quickly at first.
    let growth = select(life, 1.0 - (1.0 - life) * (1.0 - life), particle.look == PUFF);
    var size = mix(particle.start_size, particle.end_size, growth);
    let pixel = 2.0 * frame.camera_up.w * distance / f32(textureDimensions(depth_texture).y);
    // What is smaller than a pixel becomes fainter instead.
    let visible = min(size / (0.7 * pixel), 1.0);
    size = max(size, 0.7 * pixel);

    var right = frame.camera_right.xyz / frame.camera_right.w;
    var up = frame.camera_up.xyz / frame.camera_up.w;
    var stretch = 1.0;
    if particle.look == SPARK {
        // As long as the way it moves while the shutter is open.
        let view = normalize(offset);
        let movement = particle.velocity / 60.0;
        let across = movement - view * dot(movement, view);
        let length = length(across);
        if length > 1e-5 {
            up = across / length;
            right = normalize(cross(up, view));
            stretch = 1.0 + length / size;
        }
    } else {
        let angle = particle.seed * 2.0 * PI + particle.spin * particle.age;
        let turned = right * cos(angle) + up * sin(angle);
        up = up * cos(angle) - right * sin(angle);
        right = turned;
    }
    let corner = vec2f(f32(vertex == 1 || vertex == 2 || vertex == 4), f32(vertex == 2 || vertex >= 4)) * 2.0 - 1.0;
    let position = particle.position + size * (right * corner.x + up * corner.y * stretch);
    out.clip_position = frame.view_projection * vec4f(position, 1.0);
    out.uv = corner;
    out.color = vec4f(particle.color.rgb, particle.color.a * visible);
    out.glow = particle.glow * visible * visible;
    out.look = particle.look;
    out.state = vec4f(particle.seed, life, distance, size);
    out.right = right;
    out.up = up;
    out.stretch = stretch;
    out.fog = fog_at(position);

    if particle.look == PUFF || particle.look == CHUNK {
        let above = textureSampleLevel(sky_diffuse, linear_sampler, vec3f(0.0, 1.0, 0.0), 0.0).rgb;
        let below = textureSampleLevel(sky_diffuse, linear_sampler, vec3f(0.0, -1.0, 0.0), 0.0).rgb;
        var light = 0.5 * (above + below);
        for (var i = 0u; i < lights.count.x; i++) {
            let source = lights.sources[i];
            let away = source.position.xyz - particle.position;
            let squared = dot(away, away);
            let fraction = squared / (source.position.w * source.position.w);
            if fraction < 1.0 {
                let fade = 1.0 - fraction * fraction;
                light += source.color.rgb * fade * fade / max(squared, 0.02) / (4.0 * PI);
            }
        }
        out.light = light;
        if frame.sun_color.w > 0.0 {
            let toward = frame.to_sun.xyz;
            let visibility = cloud_visibility(particle.position)
                * sun_visibility(particle.position, toward, vec2f(f32(index), 0.0));
            let tint = sun_tint(particle.position, toward, vec2f(f32(index), 0.0));
            // Smoke scatters more light forward than to the sides.
            let facing = dot(normalize(offset), toward);
            let phase = 0.22 + 0.5 * pow(saturate(0.5 + 0.5 * facing), 6.0);
            out.sunlight = frame.sun_color.rgb * tint * visibility * phase;
        }
    }
    return out;
}

fn hash(p: vec2f) -> f32 {
    let q = fract(p * vec2f(0.1031, 0.1030));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x);
}

fn noise(p: vec2f) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    let t = f * f * (3.0 - 2.0 * f);
    let a = mix(hash(cell), hash(cell + vec2f(1.0, 0.0)), t.x);
    let b = mix(hash(cell + vec2f(0.0, 1.0)), hash(cell + vec2f(1.0, 1.0)), t.x);
    return mix(a, b, t.y);
}

fn clouds(p: vec2f) -> f32 {
    return 0.55 * noise(p) + 0.28 * noise(p * 2.1 + 5.3) + 0.17 * noise(p * 4.3 + 9.1);
}

@fragment
fn fs_particle(in: ParticleOutput) -> @location(0) vec4f {
    let color = particle_color(in);
    // What only glows hides nothing, so it gets weaker without becoming foggy.
    return vec4f(color.rgb * (1.0 - in.fog) + frame.fog_color.rgb * in.fog * color.a, color.a);
}

// Already multiplied by alpha, which is how much it covers.
fn particle_color(in: ParticleOutput) -> vec4f {
    let seed = in.state.x;
    let life = in.state.y;
    let distance = in.state.z;
    let size = in.state.w;
    let depth = textureLoad(depth_texture, vec2i(in.clip_position.xy), 0);
    let gap = frame.camera_forward.w / max(depth, 1e-7) - distance;
    let r = length(in.uv);
    if SIDE != 0 {
        let glass = textureLoad(glass_texture, vec2i(in.clip_position.xy), 0);
        let is_behind = distance * glass > frame.camera_forward.w;
        if is_behind != (SIDE == 1) {
            discard;
        }
    }

    if in.look == PUFF {
        let offset = vec2f(seed * 91.0, seed * 47.0);
        let shape = clouds(in.uv * 2.2 + offset + vec2f(0.0, life * 0.7));
        let dense = smoothstep(0.0, 0.75, 1.0 - r - 0.75 * (1.0 - shape) + 0.3);
        // Without hard edges where it touches something, and in front of the camera.
        let soft = saturate(gap / (0.6 * size)) * saturate((distance - 0.12) / 0.35);
        let fade = (1.0 - life) * (1.0 - life) * smoothstep(0.0, 0.04, life + 0.01);
        let cover = in.color.a * dense * soft * fade * (1.0 - smoothstep(0.85, 1.0, r));
        // As if it was a ball.
        let front = normalize(cross(in.right, in.up));
        let normal = normalize(in.right * in.uv.x + in.up * in.uv.y + front * sqrt(max(1.0 - r * r, 0.0)));
        let side = 0.7 + 0.5 * dot(normal, frame.to_sun.xyz);
        let light = in.light + in.sunlight * side;
        return vec4f((in.color.rgb * light + in.glow * fade) * cover, cover);
    }
    if gap < 0.0 || (r > 1.0 && in.look != SPARK) {
        discard;
    }
    if in.look == SPARK {
        // The ends are round, however long it is.
        let along = max(abs(in.uv.y) * in.stretch - (in.stretch - 1.0), 0.0);
        let d = length(vec2f(in.uv.x, along));
        let bright = saturate(1.0 - d);
        // It cools down, from yellow to red.
        let cold = vec3f(1.0, mix(1.0, 0.35, life), mix(1.0, 0.1, life));
        return vec4f(in.glow * cold * bright * bright * (1.0 - life), 0.0);
    }
    if in.look == FLAME {
        // Rays in random directions.
        let angle = atan2(in.uv.y, in.uv.x);
        let rays = noise(vec2f(angle * 2.5 + seed * 60.0, seed * 13.0));
        let reach = 0.35 + 0.65 * rays;
        let core = saturate(1.0 - r / reach);
        let flicker = 0.6 + 0.8 * clouds(in.uv * 3.0 + seed * 71.0);
        let bright = core * core * flicker * (1.0 - life);
        let hot = mix(vec3f(1.0, 0.45, 0.15), vec3f(1.0), saturate(core * 1.6));
        return vec4f(in.glow * hot * bright, 0.0);
    }
    // A lump.
    let lump = 0.55 + 0.45 * noise(in.uv * 2.0 + seed * 57.0);
    if r > lump {
        discard;
    }
    let front = normalize(cross(in.right, in.up));
    let q = in.uv / lump;
    let normal = normalize(in.right * q.x + in.up * q.y + front * sqrt(max(1.0 - dot(q, q), 0.0)));
    let light = in.light + in.sunlight * 1.4 * saturate(dot(normal, frame.to_sun.xyz));
    let cover = in.color.a * smoothstep(1.0, 0.85, life);
    return vec4f((in.color.rgb * light + in.glow) * cover, cover);
}
