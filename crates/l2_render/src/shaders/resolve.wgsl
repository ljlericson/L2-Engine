// Averages the samples of a pixel.
//
// Next to something very bright, the plain average is so bright that the edge looks jagged on
// the screen. If bright samples count less, it becomes as smooth as others (Karis 2013).
fn resolved(samples: texture_multisampled_2d<f32>, pixel: vec2i) -> vec3f {
    let count = i32(textureNumSamples(samples));
    let is_smooth = frame.screen.w > 0.0;
    var sum = vec3f(0.0);
    var total = 0.0;
    for (var i = 0; i < count; i++) {
        let color = textureLoad(samples, pixel, i).rgb;
        let brightness = max(max(color.r, color.g), color.b) * frame.post.x;
        let weight = select(1.0, 1.0 / (1.0 + brightness), is_smooth);
        sum += color * weight;
        total += weight;
    }
    return sum / total;
}
