// Follows view rays through a layer of clouds and adds up the light that is
// scattered towards the camera. All distances are in kilometers.
//
// The result has half the resolution of the scene. Each frame only follows the ray of every
// second pixel in both directions, with random step offsets, and takes turns between the four
// ways to do that. Averaging this with previous frames removes the noise.

struct Clouds {
    // x: bottom, y: thickness, z: coverage, w: extinction per kilometer.
    layer: vec4f,
    // xy: distance moved by the wind, z: how much new rays count, or 1 if there is no
    // previous frame, w: number of steps.
    motion: vec4f,
    // xy: which pixels it is the turn of, zw: size of the result.
    grid: vec4f,
    // Sunlight at the height of the clouds.
    sun_color: vec4f,
}

@group(0) @binding(1) var<uniform> clouds: Clouds;
@group(0) @binding(2) var shape_noise: texture_3d<f32>;
@group(0) @binding(3) var detail_noise: texture_3d<f32>;
@group(0) @binding(4) var noise_sampler: sampler;
@group(0) @binding(5) var sky_texture: texture_cube<f32>;
@group(0) @binding(6) var sky_diffuse: texture_cube<f32>;
@group(0) @binding(7) var linear_sampler: sampler;
@group(0) @binding(8) var history: texture_2d<f32>;
@group(0) @binding(9) var latest: texture_2d<f32>;

fn remap(value: f32, low: f32, high: f32) -> f32 {
    return saturate((value - low) / (high - low));
}

// Cloud density from 0 to 1. `h` is the relative height within the layer.
fn cloud_density(horizontal: vec2f, h: f32, detailed: bool) -> f32 {
    if h <= 0.0 || h >= 1.0 {
        return 0.0;
    }
    let position = horizontal + clouds.motion.xy;
    // Large-scale variation groups clouds together and varies their height.
    let weather = textureSampleLevel(shape_noise, noise_sampler, vec3f(position / 37.0, 0.3).xzy, 0.0).g;
    let coverage = saturate(clouds.layer.z + (weather - 0.55) * 1.2 * (1.0 - clouds.layer.z));

    let p = vec3f(position.x, h * clouds.layer.y, position.y);
    let noise = textureSampleLevel(shape_noise, noise_sampler, p / 5.3, 0.0);
    let shape = saturate(noise.r * 0.75 + noise.g * 0.35);
    // Flat bases and rounded tops.
    let profile = remap(h, 0.0, 0.08) * remap(h, 1.0, 0.25 + 0.3 * weather);
    // An overcast sky has no gaps, so go beyond where only the peaks are clear.
    let threshold = 1.0 - coverage - 0.6 * pow(coverage, 4.0);
    var density = remap(shape * mix(0.55, 1.0, profile) * remap(profile, 0.0, 0.1), threshold, 1.0);
    if density <= 0.0 || !detailed {
        return density * coverage;
    }
    // Carve wisps into the bottom and billows into the top.
    let detail = textureSampleLevel(detail_noise, noise_sampler, p / 0.71, 0.0).r;
    let erosion = mix(detail, 1.0 - detail, saturate(h * 4.0)) * 0.4 * (1.0 - 0.6 * pow(coverage, 4.0));
    density = remap(density, erosion, 1.0);
    return density * coverage;
}

fn henyey_greenstein(cos_angle: f32, g: f32) -> f32 {
    let d = 1.0 + g * g - 2.0 * g * cos_angle;
    return (1.0 - g * g) / (4.0 * PI * d * sqrt(d));
}

// Sunlight that arrives at a point and is scattered into the view ray.
fn sun_scattering(horizontal: vec2f, h: f32, cos_angle: f32, density: f32) -> f32 {
    let to_sun = frame.to_sun.xyz;
    var depth = density * 0.02;
    var distance = 0.03;
    var step = 0.05;
    for (var i = 0; i < 6; i++) {
        let p = to_sun * distance;
        depth += cloud_density(horizontal + p.xz, h + p.y / clouds.layer.y, i < 3) * step;
        step *= 1.7;
        distance += step;
    }
    depth *= clouds.layer.w;
    // Light scattered many times goes deeper and loses its direction. Model it
    // as extra, weaker rounds of single scattering (Wrenninge 2013).
    var light = 0.0;
    var attenuation = 1.0;
    var contribution = 1.0;
    var directionality = 1.0;
    for (var i = 0; i < 6; i++) {
        let phase = mix(
            henyey_greenstein(cos_angle, 0.8 * directionality),
            henyey_greenstein(cos_angle, -0.25 * directionality),
            0.4,
        );
        light += contribution * phase * exp(-depth * attenuation);
        attenuation *= 0.32;
        contribution *= 0.85;
        directionality *= 0.45;
    }
    return light;
}

// rgb: light from the clouds, a: how much of the sky shows through.
fn march(direction: vec3f, noise: f32) -> vec4f {
    let bottom = clouds.layer.x;
    let thickness = clouds.layer.y;
    let origin = vec3f(frame.camera_position.x, 0.0, frame.camera_position.z) / 1000.0;
    // The camera is assumed to be below the clouds.
    let height = clamp(frame.camera_position.y / 1000.0, 0.001, bottom - 0.01);
    if distance_to_ground(height, direction.y) > 0.0 {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let start = distance_to_height(height, direction.y, bottom);
    let end = min(distance_to_height(height, direction.y, bottom + thickness), start + 12.0);

    let cos_angle = dot(direction, frame.to_sun.xyz);
    let sky_above = textureSampleLevel(sky_diffuse, linear_sampler, vec3f(0.0, 1.0, 0.0), 0.0).rgb;
    let sky_below = textureSampleLevel(sky_diffuse, linear_sampler, vec3f(0.0, -1.0, 0.0), 0.0).rgb;

    let steps = i32(clouds.motion.w);
    let step = (end - start) / f32(steps);
    var light = vec3f(0.0);
    var transmittance = 1.0;
    for (var i = 0; i < steps; i++) {
        let t = start + (f32(i) + noise) * step;
        let h = (height_along_ray(height, direction.y, t) - bottom) / thickness;
        let horizontal = (origin + direction * t).xz;
        let density = cloud_density(horizontal, h, true);
        if density <= 0.0 {
            continue;
        }
        let sun = clouds.sun_color.rgb * sun_scattering(horizontal, h, cos_angle, density);
        let ambient = mix(sky_below * 0.6, sky_above, saturate(h + 0.2)) * mix(0.45, 1.0, h);
        let step_transmittance = exp(-density * clouds.layer.w * step);
        light += transmittance * (sun + ambient) * (1.0 - step_transmittance);
        transmittance *= step_transmittance;
        if transmittance < 0.005 {
            transmittance = 0.0;
            break;
        }
    }

    // Distant clouds fade into the haze.
    let haze = 1.0 - exp(-pow(start / 32.0, 1.5));
    let sky = textureSampleLevel(sky_texture, linear_sampler, direction, 0.0).rgb;
    light = mix(light, sky * (1.0 - transmittance), haze);
    return vec4f(light, transmittance);
}

@fragment
fn fs_clouds(in: FullscreenOutput) -> @location(0) vec4f {
    let pixel = floor(in.position.xy) * 2.0 + clouds.grid.xy + 0.5;
    let noise = fract(pixel_noise(pixel) + frame.camera_position.w * 0.61803399);
    return march(view_direction(pixel / clouds.grid.zw), noise);
}

// Adds the latest rays to the previous frame.
@fragment
fn fs_combine(in: FullscreenOutput) -> @location(0) vec4f {
    let direction = view_direction(in.uv);
    // Clouds are so far away that only turning the camera moves them on screen.
    let previous = frame.previous_view_projection * vec4f(direction, 0.0);
    let uv = previous.xy / previous.w * vec2f(0.5, -0.5) + 0.5;
    if clouds.motion.z == 1.0 || previous.w <= 0.0 || any(uv < vec2f(0.0)) || any(uv > vec2f(1.0)) {
        let place = (in.position.xy - clouds.grid.xy - 0.5) / 2.0 + 0.5;
        return textureSampleLevel(latest, linear_sampler, place / vec2f(textureDimensions(latest)), 0.0);
    }
    let old = textureSampleLevel(history, linear_sampler, uv, 0.0);
    let pixel = vec2i(in.position.xy);
    if any((pixel & vec2i(1)) != vec2i(clouds.grid.xy)) {
        return old;
    }
    return mix(old, textureLoad(latest, pixel / 2, 0), clouds.motion.z);
}

// How much sunlight passes through the clouds, by where it leaves them.
@fragment
fn fs_shadow(in: FullscreenOutput) -> @location(0) vec4f {
    let start = frame.cloud_shadow.xy + (in.uv - 0.5) * frame.cloud_shadow.z;
    let slope = frame.cloud_slope.xy;
    const STEPS = 32;
    var density = 0.0;
    for (var i = 0; i < STEPS; i++) {
        let h = (f32(i) + 0.5) / f32(STEPS);
        density += cloud_density(start + slope * h * clouds.layer.y, h, true);
    }
    let path = clouds.layer.y * sqrt(1.0 + dot(slope, slope)) / f32(STEPS);
    return vec4f(exp(-density * path * clouds.layer.w));
}
