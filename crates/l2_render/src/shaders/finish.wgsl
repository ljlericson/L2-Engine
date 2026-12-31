// The last steps on the way to the screen.

// Enlarges a picture. A smooth curve through 4x4 pixels (Catmull-Rom) looks sharper than lines
// between them. The corners matter so little that five samples between pixels are enough
// (Jimenez 2016).
fn enlarged(picture: texture_2d<f32>, linear_sampler: sampler, uv: vec2f) -> vec3f {
    let size = vec2f(textureDimensions(picture));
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
    sum += vec4f(textureSampleLevel(picture, linear_sampler, vec2f(middle.x, before.y), 0.0).rgb, 1.0) * w12.x * w0.y;
    sum += vec4f(textureSampleLevel(picture, linear_sampler, vec2f(before.x, middle.y), 0.0).rgb, 1.0) * w0.x * w12.y;
    sum += vec4f(textureSampleLevel(picture, linear_sampler, middle, 0.0).rgb, 1.0) * w12.x * w12.y;
    sum += vec4f(textureSampleLevel(picture, linear_sampler, vec2f(after.x, middle.y), 0.0).rgb, 1.0) * w3.x * w12.y;
    sum += vec4f(textureSampleLevel(picture, linear_sampler, vec2f(middle.x, after.y), 0.0).rgb, 1.0) * w12.x * w3.y;
    // The curve overshoots at edges, where bright lights would get dark rings.
    let last = vec2i(size) - 1;
    var low = vec3f(1e9);
    var high = vec3f(0.0);
    for (var i = 0; i < 4; i++) {
        let pixel = clamp(vec2i(first) + vec2i(i & 1, i >> 1), vec2i(0), last);
        let color = textureLoad(picture, pixel, 0).rgb;
        low = min(low, color);
        high = max(high, color);
    }
    return clamp(sum.rgb / sum.a, low, high);
}

// Turns square roots of colors into what the screen target expects.
fn finished(color: vec3f, position: vec2f) -> vec4f {
    var encoded = color;
    if frame.post.z > 0.0 {
        // Noise of half a step hides the bands that 8-bit colors cause in the sky. It has to
        // be applied in sRGB, which is close to a square root.
        encoded = max(color + (pixel_noise(position) - 0.5) / 255.0, vec3f(0.0));
    }
    return vec4f(encoded * encoded, 1.0);
}
