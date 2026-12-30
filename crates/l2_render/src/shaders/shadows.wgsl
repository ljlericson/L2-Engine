// How much light reaches a point from the sun and from point lights.

struct PointLight {
    // w: distance at which the light ends.
    position: vec4f,
    // Light arriving at a distance of one meter. w: radius of the source.
    color: vec4f,
    // x: index of the shadow map or -1, y: its near plane.
    shadow: vec4f,
}

struct PointLights {
    count: vec4u,
    sources: array<PointLight, 256>,
}

@group(2) @binding(0) var shadow_map: texture_depth_2d_array;
@group(2) @binding(1) var shadow_sampler: sampler_comparison;
@group(2) @binding(2) var sky_diffuse: texture_cube<f32>;
@group(2) @binding(3) var sky_specular: texture_cube<f32>;
@group(2) @binding(4) var linear_sampler: sampler;
@group(2) @binding(5) var ambient_occlusion: texture_2d<f32>;
@group(2) @binding(6) var cloud_shadow_map: texture_2d<f32>;
@group(2) @binding(7) var<uniform> lights: PointLights;
@group(2) @binding(8) var light_shadow_maps: texture_depth_cube_array;
@group(2) @binding(9) var nearest_sampler: sampler;
// What sunlight becomes on its way through glass, and in alpha how deep the first of it is.
// Bindings 10 and 11 are in `forward.wgsl`.
@group(2) @binding(12) var sun_tint_map: texture_2d_array<f32>;

struct SunPlace {
    // 4 if no map has the point.
    cascade: i32,
    coords: vec3f,
}

// Finds a point on the shadow maps of the sun.
fn find_in_sun_maps(position: vec3f, normal: vec3f, noise: f32) -> SunPlace {
    // Use the sharpest cascade that contains the point. The noise hides the seam.
    // Beyond the depth of a map, its contents say nothing about the point.
    var place: SunPlace;
    for (; place.cascade < 4; place.cascade++) {
        // Moving off the surface keeps it from shadowing itself.
        let offset_position = position + normal * frame.cascade_info[place.cascade].z * 1.5;
        place.coords = (frame.cascade_matrices[place.cascade] * vec4f(offset_position, 1.0)).xyz;
        let edge = max(abs(place.coords.x), abs(place.coords.y));
        if edge < 0.95 - 0.08 * noise && place.coords.z < 0.99 {
            break;
        }
    }
    return place;
}

// How often to look at a shadow map within a radius in pixels of the map. Each time covers
// 2x2 pixels, so small areas do not need many.
fn enough_samples(radius: f32, most: u32) -> u32 {
    return min(u32(6.0 + 4.0 * radius), most);
}

// How much sunlight gets past the objects of the scene, from 0 to 1.
//
// The blur grows with the distance between the point and whatever blocks the
// sun, like a real penumbra (percentage-closer soft shadows, Fernando 2005).
fn sun_visibility(position: vec3f, normal: vec3f, pixel: vec2f) -> f32 {
    let noise = pixel_noise(pixel);
    let place = find_in_sun_maps(position, normal, noise);
    let cascade = place.cascade;
    if cascade == 4 {
        return 1.0;
    }
    let info = frame.cascade_info[cascade];
    let coords = place.coords;
    let uv = coords.xy * vec2f(0.5, -0.5) + 0.5;
    let map_size = f32(textureDimensions(shadow_map).x);
    let width = info.x;
    let depth_range = info.y;
    let texel = info.z;
    let depth = coords.z - 0.5 * texel / depth_range;

    // How depth changes across the surface, so that samples to the side are
    // compared with the depth of the surface there.
    let toward_sun = max(dot(normal, frame.to_sun.xyz), 0.1);
    let slope = vec2f(dot(normal, frame.sun_right.xyz), dot(normal, frame.sun_up.xyz))
        / toward_sun / depth_range;

    let max_radius = 0.02 * width;
    let search_radius = clamp(frame.to_sun.w * 20.0, 2.0 * texel, max_radius);
    var blocker_depth = 0.0;
    var blockers = 0.0;
    let most_samples = u32(frame.screen.z);
    let search_samples = most_samples / 2u;
    var direction = first_direction(noise);
    for (var i = 0u; i < search_samples; i++) {
        let offset = direction * disk_radius(i, search_samples) * search_radius;
        direction = next_direction(direction);
        let sample_uv = uv + offset * vec2f(1.0, -1.0) / width;
        let sample = textureLoad(shadow_map, vec2i(sample_uv * map_size), cascade, 0);
        if sample < depth + dot(offset, slope) {
            blocker_depth += sample;
            blockers += 1.0;
        }
    }
    if blockers == 0.0 {
        return 1.0;
    }
    let distance = max(depth - blocker_depth / blockers, 0.0) * depth_range;
    let radius = clamp(distance * frame.to_sun.w, 1.25 * texel, max_radius);
    // Everything around is in shadow, too.
    if blockers == f32(search_samples) && radius <= search_radius {
        return 0.0;
    }

    var visibility = 0.0;
    let samples = enough_samples(radius / texel, most_samples);
    direction = first_direction(noise);
    for (var i = 0u; i < samples; i++) {
        let offset = direction * disk_radius(i, samples) * radius;
        direction = next_direction(direction);
        let sample_uv = uv + offset * vec2f(1.0, -1.0) / width;
        visibility += textureSampleCompareLevel(
            shadow_map, shadow_sampler, sample_uv, cascade, depth + dot(offset, slope)
        );
    }
    return visibility / f32(samples);
}

// The color that sunlight takes on in glass and the like. Works like `sun_visibility`.
fn sun_tint(position: vec3f, normal: vec3f, pixel: vec2f) -> vec3f {
    let noise = pixel_noise(pixel);
    let place = find_in_sun_maps(position, normal, noise);
    if place.cascade == 4 || frame.cascade_info[place.cascade].w == 0.0 {
        return vec3f(1.0);
    }
    let info = frame.cascade_info[place.cascade];
    let uv = place.coords.xy * vec2f(0.5, -0.5) + 0.5;
    let map_size = f32(textureDimensions(sun_tint_map).x);
    let texel = info.x / map_size;
    // The map only knows roughly how far away things are.
    let depth = place.coords.z - 1.5 * texel / info.y - 0.001;

    let max_radius = 0.02 * info.x;
    let search_radius = clamp(frame.to_sun.w * 20.0, 1.5 * texel, max_radius);
    var glass_depth = 0.0;
    var glass = 0.0;
    let search_samples = u32(frame.screen.z) / 4u;
    for (var i = 0u; i < search_samples; i++) {
        let offset = disk_sample(i, search_samples, noise) * search_radius;
        let sample_uv = uv + offset * vec2f(1.0, -1.0) / info.x;
        let sample = textureLoad(sun_tint_map, vec2i(sample_uv * map_size), place.cascade, 0).a;
        if sample < depth {
            glass_depth += sample;
            glass += 1.0;
        }
    }
    if glass == 0.0 {
        return vec3f(1.0);
    }
    let distance = (depth - glass_depth / glass) * info.y;
    let radius = clamp(distance * frame.to_sun.w, texel, max_radius);
    var tint = vec3f(0.0);
    let samples = u32(frame.screen.z) / 2u;
    for (var i = 0u; i < samples; i++) {
        let offset = disk_sample(i, samples, noise) * radius;
        let sample_uv = uv + offset * vec2f(1.0, -1.0) / info.x;
        tint += textureSampleLevel(sun_tint_map, linear_sampler, sample_uv, place.cascade, 0.0).rgb;
    }
    return tint / f32(samples);
}

// How much sunlight gets through the clouds, from 0 to 1.
fn cloud_visibility(position: vec3f) -> f32 {
    let width = frame.cloud_shadow.z;
    if width == 0.0 {
        return 1.0;
    }
    // The map is indexed by where the sun's rays enter the bottom of the clouds.
    let rise = max(frame.cloud_shadow.w - position.y / 1000.0, 0.0);
    let entry = position.xz / 1000.0 + frame.cloud_slope.xy * rise;
    let uv = (entry - frame.cloud_shadow.xy) / width + 0.5;
    // Mirror the map beyond its edges, which has no visible seam.
    let mirrored = 1.0 - abs(fract(uv * 0.5) * 2.0 - 1.0);
    return textureSampleLevel(cloud_shadow_map, linear_sampler, mirrored, 0.0).r;
}

// The depth in a cube map of a point relative to the light.
fn cube_depth(from_light: vec3f, near: f32, bias: f32) -> f32 {
    let along = abs(from_light);
    return 1.0 - near / (max(along.x, max(along.y, along.z)) - bias);
}

// How much of a point light gets past the objects of the scene, from 0 to 1.
// Works like `sun_visibility`.
fn light_visibility(light: PointLight, position: vec3f, normal: vec3f, pixel: vec2f) -> f32 {
    let map = i32(light.shadow.x);
    if map < 0 {
        return 1.0;
    }
    let near = light.shadow.y;
    let noise = pixel_noise(pixel);
    var from_light = position - light.position.xyz;
    let along = abs(from_light);
    let texel = 2.0 * max(along.x, max(along.y, along.z))
        / f32(textureDimensions(light_shadow_maps).x);
    // Moving off the surface keeps it from shadowing itself.
    from_light += normal * texel * 1.5;
    let bias = 0.5 * texel;
    let distance = length(from_light);

    // Samples are spread over a disk around the point that faces the light, and
    // compared with the depth of the surface in the same direction.
    let forward = from_light / distance;
    let right = normalize(cross(forward, select(vec3f(0.0, 1.0, 0.0), vec3f(1.0, 0.0, 0.0), abs(forward.y) > 0.9)));
    let up = cross(right, forward);
    let facing = min(dot(from_light, normal), -1e-4 * distance);

    let max_radius = 0.15 * distance;
    let search_radius = clamp(light.color.w * 4.0, 2.0 * texel, max(max_radius, 2.0 * texel));
    var penumbra = 0.0;
    var blockers = 0.0;
    let search_samples = u32(frame.screen.z * 0.375);
    var turn = first_direction(noise);
    for (var i = 0u; i < search_samples; i++) {
        let offset = turn * disk_radius(i, search_samples) * search_radius;
        turn = next_direction(turn);
        let direction = from_light + right * offset.x + up * offset.y;
        let surface = direction * facing / min(dot(direction, normal), 0.5 * facing);
        let depth = cube_depth(surface, near, bias);
        let sample = textureSampleLevel(light_shadow_maps, nearest_sampler, direction, map, 0);
        if sample < depth {
            // The distance from blocker to surface, relative to that from the
            // light to the blocker.
            penumbra += (1.0 - sample) / (1.0 - depth) - 1.0;
            blockers += 1.0;
        }
    }
    if blockers == 0.0 {
        return 1.0;
    }
    let radius = clamp(penumbra / blockers * light.color.w, 1.25 * texel, max(max_radius, 1.25 * texel));
    if blockers == f32(search_samples) && radius <= search_radius {
        return 0.0;
    }

    var visibility = 0.0;
    let samples = enough_samples(radius / texel, u32(frame.screen.z * 0.75));
    turn = first_direction(noise);
    for (var i = 0u; i < samples; i++) {
        let offset = turn * disk_radius(i, samples) * radius;
        turn = next_direction(turn);
        let direction = from_light + right * offset.x + up * offset.y;
        let surface = direction * facing / min(dot(direction, normal), 0.5 * facing);
        visibility += textureSampleCompareLevel(
            light_shadow_maps, shadow_sampler, direction, map, cube_depth(surface, near, bias)
        );
    }
    return visibility / f32(samples);
}
