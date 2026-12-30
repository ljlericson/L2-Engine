// Moves particles through the air.

struct Settings {
    // w: seconds since the last frame.
    gravity: vec4f,
    // w: the time in seconds.
    wind: vec4f,
}

@group(0) @binding(0) var<uniform> settings: Settings;
@group(0) @binding(1) var<storage, read_write> particles: array<Particle>;
@group(0) @binding(2) var<storage, read> solids: Solids;

// Swirls that neither gather nor spread the air.
fn swirl(position: vec3f, time: f32) -> vec3f {
    var sum = vec3f(0.0);
    var p = position * 2.1 + vec3f(0.0, -0.6 * time, 0.0);
    var strength = 1.0;
    for (var i = 0; i < 3; i++) {
        sum += strength * vec3f(
            sin(p.y + 0.3 * time) + cos(p.z * 1.3),
            0.7 * (sin(p.z - 0.2 * time) + cos(p.x * 1.2)),
            sin(p.x + 0.25 * time) + cos(p.y * 1.1),
        );
        p = p.yzx * 2.3 + 1.7;
        strength *= 0.55;
    }
    return 0.5 * sum;
}

@compute @workgroup_size(64)
fn cs_move(@builtin(global_invocation_id) id: vec3u) {
    var particle = particles[id.x];
    let dt = settings.gravity.w;
    if particle.age >= particle.lifetime {
        return;
    }
    particle.age += dt;
    var acceleration = settings.gravity.xyz * particle.gravity;
    if particle.turbulence > 0.0 {
        acceleration += particle.turbulence * swirl(particle.position, settings.wind.w);
    }
    let air = settings.wind.xyz;
    particle.velocity = air + (particle.velocity - air) * exp(-particle.drag * dt) + acceleration * dt;
    let start = particle.position;
    var end = start + particle.velocity * dt;
    if particle.bounce >= 0.0 {
        for (var i = 0u; i < solids.count; i++) {
            let solid = solids.all[solids.near[i]];
            let push = push_out(solid, start, end, 0.004);
            let depth = length(push);
            if depth == 0.0 {
                continue;
            }
            let normal = push / depth;
            end += push;
            let moving = surface_velocity(solid, end);
            let relative = particle.velocity - moving;
            let toward = min(dot(relative, normal), 0.0);
            // Friction, and a bounce that is a little different for each.
            let along = (relative - normal * dot(relative, normal)) * 0.7;
            let rough = normalize(vec3f(particle.seed, fract(particle.seed * 7.3), fract(particle.seed * 31.7)) - 0.5);
            let rebound = -toward * particle.bounce;
            particle.velocity = moving + along + normal * rebound + rough * rebound * 0.4;
            particle.spin *= 0.6;
        }
    }
    particle.position = end;
    particles[id.x] = particle;
}
