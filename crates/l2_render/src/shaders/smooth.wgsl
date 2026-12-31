// Smooths what is still jagged in the finished picture, such as reflections, the edges of
// shadows and everything seen through glass. This follows FXAA 3.11 by Timothy Lottes: find
// edges by their contrast, look for both ends of each, and move the color across it by as much
// as the edge would cover of the pixel.
//
// The picture contains the square roots of colors, which is close to how bright they look.

@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(3) var linear_sampler: sampler;

// Less contrast than this is not an edge, compared to the brighter side and in total.
const RELATIVE_CONTRAST = 0.125;
const LEAST_CONTRAST = 0.04;
// How much single pixels are blended with their surroundings. More would blur textures.
const SOFTNESS = 0.4;

fn brightness_at(uv: vec2f) -> f32 {
    return brightness(textureSampleLevel(picture, linear_sampler, uv, 0.0).rgb);
}

fn brightness(color: vec3f) -> f32 {
    return dot(color, vec3f(0.299, 0.587, 0.114));
}

fn neighbor(pixel: vec2i, x: i32, y: i32) -> f32 {
    let last = vec2i(textureDimensions(picture)) - 1;
    return brightness(textureLoad(picture, clamp(pixel + vec2i(x, y), vec2i(0), last), 0).rgb);
}

fn smoothed(position: vec2f) -> vec3f {
    let pixel = vec2i(position);
    let color = textureLoad(picture, pixel, 0).rgb;
    let center = brightness(color);
    let north = neighbor(pixel, 0, -1);
    let south = neighbor(pixel, 0, 1);
    let west = neighbor(pixel, -1, 0);
    let east = neighbor(pixel, 1, 0);
    let highest = max(center, max(max(north, south), max(west, east)));
    let lowest = min(center, min(min(north, south), min(west, east)));
    let contrast = highest - lowest;
    if contrast < max(LEAST_CONTRAST, highest * RELATIVE_CONTRAST) {
        return color;
    }

    let north_west = neighbor(pixel, -1, -1);
    let north_east = neighbor(pixel, 1, -1);
    let south_west = neighbor(pixel, -1, 1);
    let south_east = neighbor(pixel, 1, 1);
    let sides = north + south + west + east;
    let corners = north_west + north_east + south_west + south_east;

    // How different the pixel is from everything around it.
    let average = (2.0 * sides + corners) / 12.0;
    let odd = smoothstep(0.0, 1.0, saturate(abs(average - center) / contrast));
    let blend = odd * odd * SOFTNESS;

    let across_rows = abs(north_west + south_west - 2.0 * west)
        + 2.0 * abs(north + south - 2.0 * center)
        + abs(north_east + south_east - 2.0 * east);
    let across_columns = abs(north_west + north_east - 2.0 * north)
        + 2.0 * abs(west + east - 2.0 * center)
        + abs(south_west + south_east - 2.0 * south);
    let is_horizontal = across_rows >= across_columns;

    // The edge is on the side with more contrast.
    let texel = 1.0 / vec2f(textureDimensions(picture));
    let before = select(west, north, is_horizontal);
    let after = select(east, south, is_horizontal);
    let is_before = abs(before - center) >= abs(after - center);
    let other = select(after, before, is_before);
    let sign = select(1.0, -1.0, is_before);
    let away = select(vec2f(texel.x, 0.0), vec2f(0.0, texel.y), is_horizontal) * sign;
    let along = select(vec2f(0.0, texel.y), vec2f(texel.x, 0.0), is_horizontal);

    // Follow the edge in both directions. Each sample is between the two sides, where the
    // brightness is halfway between theirs until the edge ends.
    let middle = (center + other) / 2.0;
    let enough = max(abs(before - center), abs(after - center)) / 4.0;
    let uv = position * texel;
    var strides = array(1.0, 1.5, 2.0, 2.0, 2.0, 2.0, 4.0, 8.0);
    var difference: array<f32, 2>;
    var distance: array<f32, 2>;
    for (var side = 0; side < 2; side++) {
        let direction = along * select(1.0, -1.0, side == 0);
        var place = uv + away / 2.0;
        for (var i = 0; i < 8; i++) {
            distance[side] += strides[i];
            difference[side] = brightness_at(place + direction * distance[side]) - middle;
            if abs(difference[side]) >= enough {
                break;
            }
        }
    }

    // Closer to the end where the edge moves into this pixel, it covers more of it.
    let nearer = select(1, 0, distance[0] < distance[1]);
    let is_inside = (difference[nearer] < 0.0) != (center < middle);
    let covered = 0.5 - distance[nearer] / (distance[0] + distance[1]);
    let shift = max(select(0.0, covered, is_inside), blend);
    return textureSampleLevel(picture, linear_sampler, uv + away * shift, 0.0).rgb;
}

@fragment
fn fs_smooth(in: FullscreenOutput) -> @location(0) vec4f {
    return vec4f(smoothed(in.position.xy), 1.0);
}

@fragment
fn fs_smooth_and_finish(in: FullscreenOutput) -> @location(0) vec4f {
    return finished(smoothed(in.position.xy), in.position.xy);
}

@fragment
fn fs_enlarge(in: FullscreenOutput) -> @location(0) vec4f {
    return finished(enlarged(picture, linear_sampler, in.uv), in.position.xy);
}
