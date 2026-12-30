// Turns the brightness of the scene into colors that a screen can show.

@group(0) @binding(1) var scene_texture: texture_2d<f32>;
@group(0) @binding(2) var bloom_texture: texture_2d<f32>;
@group(0) @binding(3) var linear_sampler: sampler;

// AgX by Troy Sobotka, in the approximation by Benjamin Wrensch. Unlike simpler
// curves it lets very bright colors fade to white, as film does.
fn agx(color: vec3f) -> vec3f {
    const INPUT = mat3x3f(
        0.842479062253094, 0.0423282422610123, 0.0423756549057051,
        0.0784335999999992, 0.878468636469772, 0.0784336,
        0.0792237451477643, 0.0791661274605434, 0.879142973793104,
    );
    const OUTPUT = mat3x3f(
        1.19687900512017, -0.0528968517574562, -0.0529716355144438,
        -0.0980208811401368, 1.15190312990417, -0.0980434501171241,
        -0.0990297440797205, -0.0989611768448433, 1.15107367264116,
    );
    const MIN_EV = -12.47393;
    const MAX_EV = 4.026069;
    let x = saturate((log2(max(INPUT * color, vec3f(1e-10))) - MIN_EV) / (MAX_EV - MIN_EV));
    let x2 = x * x;
    let x4 = x2 * x2;
    var result = 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x
        + 0.4298 * x2 + 0.1191 * x - 0.00232;
    // A little more contrast and saturation than the neutral look.
    result = pow(max(result, vec3f(0.0)), vec3f(1.2));
    let luma = dot(result, vec3f(0.2126, 0.7152, 0.0722));
    result = luma + (result - luma) * 1.25;
    // The curve is made for screens with a gamma of 2.2.
    return pow(saturate(OUTPUT * result), vec3f(2.2));
}

// Enlarges the scene. A smooth curve through 4x4 pixels (Catmull-Rom) looks sharper than
// lines between them. The corners matter so little that five samples between pixels are
// enough (Jimenez 2016).
fn enlarged(uv: vec2f) -> vec3f {
    let size = vec2f(textureDimensions(scene_texture));
    let place = uv * size - 0.5;
    let first = floor(place);
    let f = place - first;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let before = (first - 0.5) / size;
    let middle = (first + 0.5 + w2 / w12) / size;
    let after = (first + 2.5) / size;
    var sum = vec4f(0.0);
    sum += vec4f(textureSampleLevel(scene_texture, linear_sampler, vec2f(middle.x, before.y), 0.0).rgb, 1.0) * w12.x * w0.y;
    sum += vec4f(textureSampleLevel(scene_texture, linear_sampler, vec2f(before.x, middle.y), 0.0).rgb, 1.0) * w0.x * w12.y;
    sum += vec4f(textureSampleLevel(scene_texture, linear_sampler, middle, 0.0).rgb, 1.0) * w12.x * w12.y;
    sum += vec4f(textureSampleLevel(scene_texture, linear_sampler, vec2f(after.x, middle.y), 0.0).rgb, 1.0) * w3.x * w12.y;
    sum += vec4f(textureSampleLevel(scene_texture, linear_sampler, vec2f(middle.x, after.y), 0.0).rgb, 1.0) * w12.x * w3.y;
    // The curve overshoots at edges, where bright lights would get dark rings.
    let last = vec2i(size) - 1;
    var low = vec3f(1e9);
    var high = vec3f(0.0);
    for (var i = 0; i < 4; i++) {
        let pixel = clamp(vec2i(first) + vec2i(i & 1, i >> 1), vec2i(0), last);
        let color = textureLoad(scene_texture, pixel, 0).rgb;
        low = min(low, color);
        high = max(high, color);
    }
    return clamp(sum.rgb / sum.a, low, high);
}

@fragment
fn fs_post(in: FullscreenOutput) -> @location(0) vec4f {
    var color: vec3f;
    if frame.post.w > 0.0 {
        color = enlarged(in.uv);
    } else {
        color = textureLoad(scene_texture, vec2i(in.position.xy), 0).rgb;
    }
    let bloom = textureSampleLevel(bloom_texture, linear_sampler, in.uv, 0.0).rgb;
    color = mix(color, bloom, frame.post.y) * frame.post.x;
    if frame.post.z > 0.0 {
        color = agx(color);
        // Noise of half a step hides the bands that 8-bit colors cause in the
        // sky. It has to be applied in sRGB, which is close to a square root.
        let noise = (pixel_noise(in.position.xy) - 0.5) / 255.0;
        let encoded = max(sqrt(color) + noise, vec3f(0.0));
        color = encoded * encoded;
    }
    return vec4f(color, 1.0);
}
