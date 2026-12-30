// Generates the repeating 3D noise that clouds are made of.

@group(0) @binding(0) var output: texture_storage_3d<rgba8unorm, write>;

// Hashes a grid cell to three numbers from 0 to 1 (pcg3d, Jarzynski 2020).
fn random_cell(cell: vec3i, period: i32, seed: u32) -> vec3f {
    let wrapped = ((cell % period) + period) % period;
    var v = (vec3u(wrapped) + seed * 131u) * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3u(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return vec3f(v) * 2.3283064e-10;
}

// Smooth random variation, about 0 to 1.
fn perlin(position: vec3f, period: i32) -> f32 {
    let p = position * f32(period);
    let cell = vec3i(floor(p));
    let f = fract(p);
    let blend = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    var corners: array<f32, 8>;
    for (var i = 0; i < 8; i++) {
        let corner = vec3i(i & 1, (i >> 1) & 1, i >> 2);
        let gradient = random_cell(cell + corner, period, 7u) * 2.0 - 1.0;
        corners[i] = dot(gradient, f - vec3f(corner));
    }
    let x = vec4f(
        mix(corners[0], corners[1], blend.x),
        mix(corners[2], corners[3], blend.x),
        mix(corners[4], corners[5], blend.x),
        mix(corners[6], corners[7], blend.x),
    );
    return mix(mix(x.x, x.y, blend.y), mix(x.z, x.w, blend.y), blend.z) + 0.5;
}

// Round blobs, 1 at their centers.
fn worley(position: vec3f, period: i32) -> f32 {
    let p = position * f32(period);
    let cell = vec3i(floor(p));
    let f = fract(p);
    var nearest = 1.0;
    for (var i = 0; i < 27; i++) {
        let offset = vec3i(i % 3, (i / 3) % 3, i / 9) - 1;
        let delta = vec3f(offset) + random_cell(cell + offset, period, 3u) - f;
        nearest = min(nearest, dot(delta, delta));
    }
    return 1.0 - sqrt(nearest);
}

// r: billowing shapes, gba: blobs of decreasing size.
@compute @workgroup_size(4, 4, 4)
fn generate_shape(@builtin(global_invocation_id) texel: vec3u) {
    let p = (vec3f(texel) + 0.5) / vec3f(textureDimensions(output));
    let smooth_noise = (perlin(p, 4) - 0.5) + (perlin(p, 8) - 0.5) * 0.5
        + (perlin(p, 16) - 0.5) * 0.25 + (perlin(p, 32) - 0.5) * 0.125 + 0.5;
    let w4 = worley(p, 4);
    let w8 = worley(p, 8);
    let w16 = worley(p, 16);
    let w32 = worley(p, 32);
    let blobs = w4 * 0.625 + w8 * 0.25 + w16 * 0.125;
    let billows = saturate(mix(blobs, 1.0, saturate(smooth_noise)) * 1.0);
    let shape = saturate((billows - 0.45) / 0.55);
    textureStore(output, texel, vec4f(shape, blobs, w8 * 0.625 + w16 * 0.25 + w32 * 0.125, w16));
}

// Fine blobs in r.
@compute @workgroup_size(4, 4, 4)
fn generate_detail(@builtin(global_invocation_id) texel: vec3u) {
    let p = (vec3f(texel) + 0.5) / vec3f(textureDimensions(output));
    let detail = worley(p, 4) * 0.625 + worley(p, 8) * 0.25 + worley(p, 16) * 0.125;
    textureStore(output, texel, vec4f(detail, 0.0, 0.0, 1.0));
}
