// What the simulation of liquids and their drawing have in common.

struct Liquid {
    // How much light is blocked per meter. w: viscosity, from 0 to 1.
    density: vec4f,
    // The light that deep liquid scatters back. w: how well it sticks to surfaces.
    color: vec4f,
    // What it leaves behind. w: how much that covers.
    stain: vec4f,
    // x: seconds until it is gone, y: seconds until stains fade, z: roughness of dry stains.
    times: vec4f,
}

// Mirrors `ParticleRaw` in `liquid.rs`.
struct Particle {
    position: vec3f,
    age: f32,
    velocity: vec3f,
    liquid: u32,
    // Of the surface that it touches.
    normal: vec3f,
    // 0 if it touches nothing. Otherwise the place of the solid plus one. The highest bit is
    // set once it has left a stain while resting.
    contact: u32,
    // How far it has slid since the last stain.
    slid: f32,
    // A random number from 0 to 1 that never changes.
    seed: f32,
    // Seconds since it began to touch something.
    settled: f32,
    pad: f32,
}

const RESTED = 0x80000000u;

struct Stain {
    // Relative to the solid.
    position: vec3f,
    // The place of the solid, and its generation times 65536.
    solid: u32,
    normal: vec3f,
    radius: f32,
    // The direction in which it is elongated, with the factor as its length.
    along: vec3f,
    liquid: u32,
    // When it was made.
    time: f32,
    seed: f32,
    pad_0: f32,
    pad_1: f32,
}

// Something to look up neighbors with, which spreads evenly from 0 to 1.
fn random(seed: f32) -> f32 {
    return fract(sin(seed * 1271.7) * 43758.547);
}
