// What the movement of particles and their drawing have in common.

// Mirrors `ParticleRaw` in `particles.rs`.
struct Particle {
    position: vec3f,
    age: f32,
    velocity: vec3f,
    // In seconds. 0 for places that are not used.
    lifetime: f32,
    // Light that it reflects. w: how much it covers.
    color: vec4f,
    // Light that it gives off.
    glow: vec3f,
    look: u32,
    start_size: f32,
    end_size: f32,
    // How quickly the air slows it down, in 1/s.
    drag: f32,
    // Multiplies gravity.
    gravity: f32,
    // How strongly swirls in the air move it, in m/s².
    turbulence: f32,
    // The speed that is left after hitting something, or -1 to pass through everything.
    bounce: f32,
    // A random number from 0 to 1.
    seed: f32,
    // In radians per second.
    spin: f32,
}

const PUFF = 0u;
const SPARK = 1u;
const FLAME = 2u;
const CHUNK = 3u;
