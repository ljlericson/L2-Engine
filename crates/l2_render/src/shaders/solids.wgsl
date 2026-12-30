// The shapes that particles and liquids cannot enter. Needs a binding called `solids`.

const NOTHING = 0u;
// A line with a radius. Spheres have a length of zero.
const CAPSULE = 1u;
const CUBOID = 2u;
const HALF_SPACE = 3u;

struct Solid {
    rotation: vec4f,
    position: vec3f,
    kind: u32,
    // Half of its length along each axis.
    size: vec3f,
    radius: f32,
    velocity: vec3f,
    // How far it extends from its position.
    reach: f32,
    spin: vec3f,
    // Changes when something else takes its place.
    generation: u32,
}

struct Solids {
    // How many of `near` are used.
    count: u32,
    pad_0: u32,
    pad_1: u32,
    pad_2: u32,
    // Those that matter for the simulation.
    near: array<u32, 1024>,
    all: array<Solid, 1024>,
}

fn rotate(rotation: vec4f, v: vec3f) -> vec3f {
    let t = 2.0 * cross(rotation.xyz, v);
    return v + rotation.w * t + cross(rotation.xyz, t);
}

fn rotate_back(rotation: vec4f, v: vec3f) -> vec3f {
    return rotate(vec4f(-rotation.xyz, rotation.w), v);
}

struct Distance {
    // Negative inside.
    distance: f32,
    // Where that grows the fastest, relative to the solid.
    normal: vec3f,
}

// `p` is relative to the solid.
fn distance_to(solid: Solid, p: vec3f) -> Distance {
    var result: Distance;
    if solid.kind == HALF_SPACE {
        result.normal = vec3f(0.0, 1.0, 0.0);
        result.distance = p.y;
    } else if solid.kind == CUBOID {
        let q = abs(p) - solid.size;
        let side = select(vec3f(-1.0), vec3f(1.0), p >= vec3f(0.0));
        if max(q.x, max(q.y, q.z)) <= 0.0 {
            // Toward the closest face.
            if q.x >= q.y && q.x >= q.z {
                result.normal = vec3f(side.x, 0.0, 0.0);
                result.distance = q.x;
            } else if q.y >= q.z {
                result.normal = vec3f(0.0, side.y, 0.0);
                result.distance = q.y;
            } else {
                result.normal = vec3f(0.0, 0.0, side.z);
                result.distance = q.z;
            }
        } else {
            let outside = max(q, vec3f(0.0));
            result.distance = length(outside);
            result.normal = outside * side / max(result.distance, 1e-9);
        }
    } else {
        let offset = p - vec3f(0.0, clamp(p.y, -solid.size.y, solid.size.y), 0.0);
        let far = length(offset);
        result.normal = select(vec3f(1.0, 0.0, 0.0), offset / max(far, 1e-9), far > 1e-7);
        result.distance = far - solid.radius;
    }
    return result;
}

// Whether something that moves from `start` to `end`, both relative to a cuboid, enters it
// on the way. Returns the axis with the sign of the side, or zero.
fn entered_side(size: vec3f, start: vec3f, end: vec3f) -> vec3f {
    let movement = end - start;
    let inverse = 1.0 / select(movement, vec3f(1e-9), abs(movement) < vec3f(1e-9));
    let first = (-size - start) * inverse;
    let second = (size - start) * inverse;
    let enter = min(first, second);
    let leave = max(first, second);
    let entry = max(enter.x, max(enter.y, enter.z));
    if entry < 0.0 || entry > 1.0 || entry > min(leave.x, min(leave.y, leave.z)) {
        return vec3f(0.0);
    }
    let is_entry = enter == vec3f(entry);
    let axis = select(
        select(vec3f(0.0, 0.0, 1.0), vec3f(0.0, 1.0, 0.0), is_entry.y),
        vec3f(1.0, 0.0, 0.0),
        is_entry.x,
    );
    return -sign(movement) * axis;
}

fn surface_velocity(solid: Solid, position: vec3f) -> vec3f {
    return solid.velocity + cross(solid.spin, position - solid.position);
}

// How far something with this radius has to move to be outside of a solid. `start` is where
// it came from.
fn push_out(solid: Solid, start: vec3f, position: vec3f, radius: f32) -> vec3f {
    let away = position - solid.position;
    // Far too far away, except perhaps for something very fast.
    if solid.kind != HALF_SPACE
        && length(away) > solid.reach + radius + distance(start, position) {
        return vec3f(0.0);
    }
    let p = rotate_back(solid.rotation, away);
    if solid.kind == CUBOID {
        // A thin wall must not let anything through, or push it out on the other side.
        let size = solid.size + radius;
        let side = entered_side(size, rotate_back(solid.rotation, start - solid.position), p);
        if any(side != vec3f(0.0)) {
            let face = dot(abs(side), size);
            return rotate(solid.rotation, side * max(face - dot(side, p), 0.0));
        }
    }
    let found = distance_to(solid, p);
    if found.distance >= radius {
        return vec3f(0.0);
    }
    return rotate(solid.rotation, found.normal * (radius - found.distance));
}
