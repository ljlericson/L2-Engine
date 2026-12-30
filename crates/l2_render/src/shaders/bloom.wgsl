// Spreads the light of bright areas, like the lens of a camera or an eye does.
// The image is repeatedly halved, then enlarged and added back up.

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;

fn tap(uv: vec2f, offset: vec2f) -> vec3f {
    let texel = 1.0 / vec2f(textureDimensions(source));
    return textureSampleLevel(source, linear_sampler, uv + offset * texel, 0.0).rgb;
}

fn downsample(uv: vec2f, soften: bool) -> vec3f {
    // Five overlapping 2x2 boxes (Jimenez 2014), which avoids flicker.
    var boxes: array<vec3f, 5>;
    boxes[0] = tap(uv, vec2f(-1.0, -1.0)) + tap(uv, vec2f(1.0, -1.0))
        + tap(uv, vec2f(-1.0, 1.0)) + tap(uv, vec2f(1.0, 1.0));
    let edges = array(
        tap(uv, vec2f(-2.0, 0.0)), tap(uv, vec2f(2.0, 0.0)),
        tap(uv, vec2f(0.0, -2.0)), tap(uv, vec2f(0.0, 2.0)),
    );
    let center = tap(uv, vec2f(0.0));
    boxes[1] = tap(uv, vec2f(-2.0, -2.0)) + edges[0] + edges[2] + center;
    boxes[2] = tap(uv, vec2f(2.0, -2.0)) + edges[1] + edges[2] + center;
    boxes[3] = tap(uv, vec2f(-2.0, 2.0)) + edges[0] + edges[3] + center;
    boxes[4] = tap(uv, vec2f(2.0, 2.0)) + edges[1] + edges[3] + center;

    var sum = vec3f(0.0);
    var total = 0.0;
    for (var i = 0; i < 5; i++) {
        let color = boxes[i] / 4.0;
        var weight = select(0.125, 0.5, i == 0);
        if soften {
            // Keeps single very bright pixels from dominating.
            weight /= 1.0 + dot(color, vec3f(0.2126, 0.7152, 0.0722));
        }
        sum += color * weight;
        total += weight;
    }
    return sum / total;
}

@fragment
fn fs_first_downsample(in: FullscreenOutput) -> @location(0) vec4f {
    return vec4f(downsample(in.uv, true), 1.0);
}

@fragment
fn fs_downsample(in: FullscreenOutput) -> @location(0) vec4f {
    return vec4f(downsample(in.uv, false), 1.0);
}

@fragment
fn fs_upsample(in: FullscreenOutput) -> @location(0) vec4f {
    var sum = tap(in.uv, vec2f(0.0)) * 4.0;
    sum += (tap(in.uv, vec2f(-1.0, 0.0)) + tap(in.uv, vec2f(1.0, 0.0))
        + tap(in.uv, vec2f(0.0, -1.0)) + tap(in.uv, vec2f(0.0, 1.0))) * 2.0;
    sum += tap(in.uv, vec2f(-1.0, -1.0)) + tap(in.uv, vec2f(1.0, -1.0))
        + tap(in.uv, vec2f(-1.0, 1.0)) + tap(in.uv, vec2f(1.0, 1.0));
    return vec4f(sum / 16.0, 1.0);
}
