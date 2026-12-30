// Computes the light of a clear sky by following sunlight through the
// atmosphere, and prepares it for lighting surfaces.

struct Sky {
    // w: haze.
    to_sun: vec4f,
    // Sunlight above the atmosphere. w: 1 for a uniform sky.
    sun_color: vec4f,
    ground_albedo: vec4f,
    uniform_color: vec4f,
    // The average brightness of the clouds. w: the part of the sky they cover.
    clouds: vec4f,
}

struct Filter {
    roughness: f32,
}

@group(0) @binding(0) var<uniform> sky: Sky;
@group(0) @binding(1) var output: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(2) var source: texture_cube<f32>;
@group(0) @binding(3) var source_sampler: sampler;
@group(0) @binding(4) var<uniform> filter_params: Filter;

const PI = 3.14159265;

// Scattering and absorption at sea level per kilometer (Hillaire 2020). The
// Rust side in `environment.rs` uses the same values.
const RAYLEIGH = vec3f(0.005802, 0.013558, 0.0331);
const MIE_SCATTERING = 0.003996;
const MIE_EXTINCTION = 0.00444;
const OZONE = vec3f(0.00065, 0.001881, 0.000085);
const ATMOSPHERE_TOP = 80.0;
const VIEW_HEIGHT = 0.05;

fn extinction(h: f32) -> vec3f {
    let ozone = max(0.0, 1.0 - abs(h - 25.0) / 15.0);
    return RAYLEIGH * exp(-h / 8.0) + MIE_EXTINCTION * sky.to_sun.w * exp(-h / 1.2) + OZONE * ozone;
}

// The fraction of sunlight that reaches a point in the atmosphere.
fn sun_transmittance(h: f32, mu: f32) -> vec3f {
    if distance_to_ground(h, mu) > 0.0 {
        return vec3f(0.0);
    }
    let end = distance_to_height(h, mu, ATMOSPHERE_TOP);
    var depth = vec3f(0.0);
    const STEPS = 10;
    for (var i = 0; i < STEPS; i++) {
        // Steps grow with distance, since the air is densest near the ground.
        let a = f32(i) / f32(STEPS);
        let b = f32(i + 1) / f32(STEPS);
        let t = end * (a * a + b * b) / 2.0;
        depth += extinction(height_along_ray(h, mu, t)) * end * (b * b - a * a);
    }
    return exp(-depth);
}

fn sky_radiance(direction: vec3f) -> vec3f {
    let to_sun = sky.to_sun.xyz;
    let mu = direction.y;
    let ground = distance_to_ground(VIEW_HEIGHT, mu);
    let hits_ground = ground > 0.0;
    let end = select(distance_to_height(VIEW_HEIGHT, mu, ATMOSPHERE_TOP), ground, hits_ground);

    let cos_angle = dot(direction, to_sun);
    let rayleigh_phase = 3.0 / (16.0 * PI) * (1.0 + cos_angle * cos_angle);
    const G = 0.8;
    let mie_phase = 3.0 / (8.0 * PI) * (1.0 - G * G) * (1.0 + cos_angle * cos_angle)
        / ((2.0 + G * G) * pow(1.0 + G * G - 2.0 * G * cos_angle, 1.5));
    // Light that was scattered more than once arrives from all directions.
    let multiple_scattering = 0.06 * smoothstep(-0.12, 0.35, to_sun.y);

    var light = vec3f(0.0);
    var transmittance = vec3f(1.0);
    const STEPS = 32;
    for (var i = 0; i < STEPS; i++) {
        let a = f32(i) / f32(STEPS);
        let b = f32(i + 1) / f32(STEPS);
        let t = end * (a * a + b * b) / 2.0;
        let dt = end * (b * b - a * a);

        let h = height_along_ray(VIEW_HEIGHT, mu, t);
        let up = normalize(vec3f(0.0, PLANET_RADIUS + VIEW_HEIGHT, 0.0) + direction * t);
        let rayleigh = RAYLEIGH * exp(-h / 8.0);
        let mie = MIE_SCATTERING * sky.to_sun.w * exp(-h / 1.2);
        let scattered = sun_transmittance(h, dot(up, to_sun))
            * (rayleigh * rayleigh_phase + mie * mie_phase)
            + (rayleigh + mie) * multiple_scattering;

        let absorbed = extinction(h);
        let step_transmittance = exp(-absorbed * dt);
        light += transmittance * scattered * (1.0 - step_transmittance) / absorbed;
        transmittance *= step_transmittance;
    }

    if hits_ground {
        // Sunlight and skylight reflected by the ground.
        let sun = sun_transmittance(0.0, to_sun.y) * max(to_sun.y, 0.0);
        let sky_light = vec3f(0.09, 0.12, 0.17) * smoothstep(-0.1, 0.4, to_sun.y);
        light += transmittance * sky.ground_albedo.rgb / PI * (sun + sky_light);
    }
    return light * sky.sun_color.rgb;
}

fn cube_direction(texel: vec3u, size: f32) -> vec3f {
    let uv = (vec2f(texel.xy) + 0.5) / size * 2.0 - 1.0;
    var direction: vec3f;
    switch texel.z {
        case 0u: { direction = vec3f(1.0, -uv.y, -uv.x); }
        case 1u: { direction = vec3f(-1.0, -uv.y, uv.x); }
        case 2u: { direction = vec3f(uv.x, 1.0, uv.y); }
        case 3u: { direction = vec3f(uv.x, -1.0, -uv.y); }
        case 4u: { direction = vec3f(uv.x, -uv.y, 1.0); }
        default: { direction = vec3f(-uv.x, -uv.y, -1.0); }
    }
    return normalize(direction);
}

@compute @workgroup_size(8, 8)
fn render_sky(@builtin(global_invocation_id) texel: vec3u) {
    let direction = cube_direction(texel, f32(textureDimensions(output).x));
    var color = sky.uniform_color.rgb;
    if sky.sun_color.w == 0.0 {
        color = sky_radiance(direction);
    }
    textureStore(output, texel.xy, texel.z, vec4f(color, 1.0));
}

// Evenly spread points in the unit square.
fn hammersley(index: u32, count: u32) -> vec2f {
    return vec2f((f32(index) + 0.5) / f32(count), f32(reverseBits(index)) * 2.3283064e-10);
}

// Rotates a vector around +Z so that it lies around `normal` instead.
fn around(normal: vec3f, v: vec3f) -> vec3f {
    let up = select(vec3f(0.0, 0.0, 1.0), vec3f(1.0, 0.0, 0.0), abs(normal.z) > 0.9);
    let tangent = normalize(cross(up, normal));
    return tangent * v.x + cross(normal, tangent) * v.y + normal * v.z;
}

// The light from a direction, including clouds. Their exact shapes do not matter
// for lighting, so they are spread evenly.
fn incoming_light(direction: vec3f) -> vec3f {
    let color = textureSampleLevel(source, source_sampler, direction, 0.0).rgb;
    return mix(color, sky.clouds.rgb, sky.clouds.w * smoothstep(0.0, 0.15, direction.y));
}

// Averages the sky over the directions that a matte surface sees.
@compute @workgroup_size(8, 8)
fn filter_diffuse(@builtin(global_invocation_id) texel: vec3u) {
    let normal = cube_direction(texel, f32(textureDimensions(output).x));
    var sum = vec3f(0.0);
    const COUNT = 512u;
    for (var i = 0u; i < COUNT; i++) {
        let random = hammersley(i, COUNT);
        let angle = 2.0 * PI * random.y;
        let r = sqrt(random.x);
        let sample = vec3f(r * cos(angle), r * sin(angle), sqrt(1.0 - random.x));
        sum += incoming_light(around(normal, sample));
    }
    textureStore(output, texel.xy, texel.z, vec4f(sum / f32(COUNT), 1.0));
}

// Averages the sky over the directions that a glossy surface reflects.
@compute @workgroup_size(8, 8)
fn filter_specular(@builtin(global_invocation_id) texel: vec3u) {
    let normal = cube_direction(texel, f32(textureDimensions(output).x));
    let alpha = filter_params.roughness * filter_params.roughness;
    var sum = vec3f(0.0);
    var total = 0.0;
    const COUNT = 128u;
    for (var i = 0u; i < COUNT; i++) {
        let random = hammersley(i, COUNT);
        let angle = 2.0 * PI * random.y;
        let cos2 = (1.0 - random.x) / (1.0 + (alpha * alpha - 1.0) * random.x);
        let sin_theta = sqrt(max(1.0 - cos2, 0.0));
        let half = around(normal, vec3f(sin_theta * cos(angle), sin_theta * sin(angle), sqrt(cos2)));
        let light = reflect(-normal, half);
        let weight = dot(normal, light);
        if weight > 0.0 {
            sum += incoming_light(light) * weight;
            total += weight;
        }
    }
    textureStore(output, texel.xy, texel.z, vec4f(sum / total, 1.0));
}
