// Geometry of rays near the surface of a planet, in kilometers. The formulas
// avoid subtracting large, nearly equal numbers, which 32-bit floats cannot do.
const PLANET_RADIUS = 6360.0;

// Distance along a ray that starts at height `h` with vertical direction
// `mu` until it rises to height `top`, which must be above `h`.
fn distance_to_height(h: f32, mu: f32, top: f32) -> f32 {
    let b = (PLANET_RADIUS + h) * mu;
    let c = (h - top) * (2.0 * PLANET_RADIUS + h + top);
    let s = sqrt(b * b - c);
    return select(s - b, -c / (b + s), b > 0.0);
}

// Distance until the ray hits the ground, or -1.
fn distance_to_ground(h: f32, mu: f32) -> f32 {
    let b = (PLANET_RADIUS + h) * mu;
    let c = h * (2.0 * PLANET_RADIUS + h);
    let discriminant = b * b - c;
    if mu >= 0.0 || discriminant < 0.0 {
        return -1.0;
    }
    return c / (sqrt(discriminant) - b);
}

fn height_along_ray(h: f32, mu: f32, t: f32) -> f32 {
    let r = PLANET_RADIUS + h;
    let d = t * (2.0 * r * mu + t);
    return h + d / (sqrt(r * r + d) + r);
}
