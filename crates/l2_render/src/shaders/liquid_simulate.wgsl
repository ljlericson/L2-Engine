// Moves liquids: position based fluids (Macklin and Müller 2013), with the surface tension
// of Akinci et al. (2013).
//
// Every step guesses where the particles go, sorts them into a grid, moves apart those that
// are too close to each other, and finds out from the result how fast they were.

struct Settings {
    // w: the length of a step in seconds.
    gravity: vec4f,
    // The distance between particles at rest, and that up to which they notice each other.
    spacing: f32,
    reach: f32,
    // The sum of the kernel over the neighbors of a particle at rest.
    rest_density: f32,
    time: f32,
    capacity: u32,
    spawned: u32,
    max_stains: u32,
    pad: u32,
    liquids: array<Liquid, 16>,
}

struct Point {
    x: f32,
    y: f32,
    z: f32,
    // Tells apart the cells that share a place in the table.
    cell: u32,
}

struct Correction {
    x: f32,
    y: f32,
    z: f32,
    lambda: f32,
}

struct Counts {
    // Particles that are left.
    alive: atomic<u32>,
    // Stains that were ever made, of those that stay and of those that fade.
    lasting: atomic<u32>,
    fading: atomic<u32>,
}

@group(0) @binding(0) var<uniform> settings: Settings;
@group(0) @binding(1) var<storage, read> spawns: array<Particle>;
@group(0) @binding(2) var<storage, read_write> particles: array<Particle>;
// The same, in the order of the grid.
@group(0) @binding(3) var<storage, read_write> sorted: array<Particle>;
@group(0) @binding(4) var<storage, read_write> points: array<Point>;
@group(0) @binding(5) var<storage, read_write> corrections: array<Correction>;
// Where the particles of each cell begin. The last one is for those that are gone.
@group(0) @binding(6) var<storage, read_write> cells: array<atomic<u32>, 65536>;
@group(0) @binding(7) var<storage, read_write> sums: array<u32, 256>;
@group(0) @binding(8) var<storage, read_write> counts: Counts;
// The arguments for dispatching a workgroup for every 64 particles, for drawing them, and
// for drawing the stains.
@group(0) @binding(9) var<storage, read_write> arguments: array<u32, 12>;
@group(0) @binding(10) var<storage, read> solids: Solids;
@group(0) @binding(11) var<storage, read_write> stains: array<Stain>;

const GONE = 65535u;
const PI = 3.14159265;

fn cell_at(position: vec3f) -> vec3i {
    return vec3i(floor(position / settings.reach));
}

fn cell_name(cell: vec3i) -> u32 {
    let part = vec3u(cell) & vec3u(1023u, 1023u, 1023u);
    return part.x | (part.y << 10) | (part.z << 20);
}

// Places in the table are shared by many cells, but hardly by any that are in use.
fn cell_place(cell: vec3i) -> u32 {
    let mixed = (u32(cell.x) * 73856093u) ^ (u32(cell.y) * 19349663u) ^ (u32(cell.z) * 83492791u);
    return (mixed ^ (mixed >> 15)) % GONE;
}

// Where a particle would be after the step if there were no others.
fn guess(particle: Particle) -> vec3f {
    return particle.position + particle.velocity * settings.gravity.w;
}

fn is_gone(particle: Particle) -> bool {
    return particle.age > settings.liquids[particle.liquid].times.x || particle.position.y < -1000.0;
}

@compute @workgroup_size(64)
fn cs_spawn(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= settings.spawned {
        return;
    }
    let place = atomicAdd(&counts.alive, 1u);
    if place < settings.capacity {
        particles[place] = spawns[id.x];
    }
}

@compute @workgroup_size(1)
fn cs_prepare() {
    let alive = min(atomicLoad(&counts.alive), settings.capacity);
    atomicStore(&counts.alive, alive);
    arguments[0] = (alive + 63) / 64;
    arguments[1] = 1;
    arguments[2] = 1;
    // Six vertices for each.
    arguments[4] = 6;
    arguments[5] = alive;
    arguments[6] = 0;
    arguments[7] = 0;
    arguments[8] = 6;
    let half = settings.max_stains / 2;
    let fading = min(atomicLoad(&counts.fading), half);
    arguments[9] = select(min(atomicLoad(&counts.lasting), half), half + fading, fading > 0);
    arguments[10] = 0;
    arguments[11] = 0;
}

@compute @workgroup_size(256)
fn cs_clear(@builtin(global_invocation_id) id: vec3u) {
    atomicStore(&cells[id.x], 0u);
}

@compute @workgroup_size(64)
fn cs_guess(@builtin(global_invocation_id) id: vec3u) {
    let alive = atomicLoad(&counts.alive);
    if id.x >= alive {
        return;
    }
    let dt = settings.gravity.w;
    var particle = particles[id.x];
    // When it gets crowded, the oldest make room.
    let crowd = f32(alive) / f32(settings.capacity);
    let old = saturate(particle.age / (0.1 * settings.liquids[particle.liquid].times.x));
    particle.age += dt * (1.0 + 60.0 * smoothstep(0.6, 0.9, crowd) * old);
    particle.velocity += settings.gravity.xyz * dt;
    // Air slows down small drops more than large ones, and every particle is small.
    particle.velocity *= 1.0 / (1.0 + 0.02 * length(particle.velocity) * dt);
    let speed = length(particle.velocity);
    particle.velocity *= min(1.0, 40.0 / max(speed, 1e-6));
    if !(speed < 1e6) {
        particle.age = 1e9;
        particle.velocity = vec3f(0.0);
        particle.position = vec3f(0.0);
    }
    particles[id.x] = particle;
    let place = select(cell_place(cell_at(guess(particle))), GONE, is_gone(particle));
    atomicAdd(&cells[place], 1u);
}

// Turns the numbers of particles in each cell into where the next cell begins, in three
// passes: within blocks of 256 cells, over all blocks, and by adding the two.

var<workgroup> block: array<u32, 256>;

fn sum_block(index: u32) {
    for (var step = 1u; step < 256; step *= 2) {
        // Everyone in the upper half of a group of `2 * step` adds the sum of the lower half.
        workgroupBarrier();
        if (index & step) != 0 {
            block[index] += block[(index & ~(2 * step - 1)) + step - 1];
        }
    }
    workgroupBarrier();
}

@compute @workgroup_size(256)
fn cs_sum_cells(
    @builtin(local_invocation_index) index: u32,
    @builtin(workgroup_id) group: vec3u,
) {
    let cell = group.x * 256 + index;
    block[index] = atomicLoad(&cells[cell]);
    sum_block(index);
    atomicStore(&cells[cell], block[index]);
    if index == 255 {
        sums[group.x] = block[index];
    }
}

@compute @workgroup_size(256)
fn cs_sum_blocks(@builtin(local_invocation_index) index: u32) {
    block[index] = sums[index];
    sum_block(index);
    sums[index] = block[index];
}

@compute @workgroup_size(256)
fn cs_add_sums(@builtin(global_invocation_id) id: vec3u) {
    let group = id.x / 256;
    if group > 0 {
        atomicAdd(&cells[id.x], sums[group - 1]);
    }
}

// Afterwards, the cells contain where they begin.
@compute @workgroup_size(64)
fn cs_sort(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= atomicLoad(&counts.alive) {
        return;
    }
    let particle = particles[id.x];
    let position = guess(particle);
    let cell = cell_at(position);
    let place = select(cell_place(cell), GONE, is_gone(particle));
    let index = atomicSub(&cells[place], 1u) - 1;
    sorted[index] = particle;
    points[index] = Point(position.x, position.y, position.z, cell_name(cell));
}

@compute @workgroup_size(1)
fn cs_count() {
    atomicStore(&counts.alive, atomicLoad(&cells[GONE]));
}

fn point_at(index: u32) -> vec3f {
    let point = points[index];
    return vec3f(point.x, point.y, point.z);
}

// Both kernels leave out constant factors.
fn density_kernel(squared: f32) -> f32 {
    let x = max(1.0 - squared / (settings.reach * settings.reach), 0.0);
    return x * x * x;
}

// The gradient of a kernel that keeps pushing at small distances.
fn push_kernel(offset: vec3f, distance: f32) -> vec3f {
    let x = max(1.0 - distance / settings.reach, 0.0);
    return offset * (-x * x * 4.0 / (max(distance, 1e-6) * settings.reach));
}

const CLUMPING = 0.004;
// In m/s² for each neighbor.
const TENSION = 3.0;

// More than this do not fit into the space, unless something is wrong.
const MOST_NEIGHBORS = 64u;

// How strongly to push for the density to become right.
@compute @workgroup_size(64)
fn cs_measure(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= atomicLoad(&counts.alive) {
        return;
    }
    let position = point_at(id.x);
    var density = 0.0;
    var gradient = vec3f(0.0);
    var squares = 0.0;
    var found = 0u;
    let home = cell_at(position);
    for (var i = 0; i < 27; i++) {
        let cell = home + vec3i(i % 3, (i / 3) % 3, i / 9) - 1;
        let place = cell_place(cell);
        let name = cell_name(cell);
        let end = atomicLoad(&cells[place + 1]);
        for (var other = atomicLoad(&cells[place]); other < end && found < MOST_NEIGHBORS; other++) {
            if points[other].cell != name {
                continue;
            }
            let offset = position - point_at(other);
            let squared = dot(offset, offset);
            if squared >= settings.reach * settings.reach {
                continue;
            }
            found++;
            density += density_kernel(squared);
            if other != id.x {
                let push = push_kernel(offset, sqrt(squared)) / settings.rest_density;
                gradient += push;
                squares += dot(push, push);
            }
        }
    }
    // Liquids resist being pressed together, but not being pulled apart.
    let excess = max(density / settings.rest_density - 1.0, 0.0);
    let relaxation = 0.05 / (settings.reach * settings.reach);
    corrections[id.x].lambda = -excess / (squares + dot(gradient, gradient) + relaxation);
}

@compute @workgroup_size(64)
fn cs_correct(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= atomicLoad(&counts.alive) {
        return;
    }
    let position = point_at(id.x);
    let lambda = corrections[id.x].lambda;
    let settled = 0.4 * settings.reach;
    var moved = vec3f(0.0);
    var found = 0u;
    let home = cell_at(position);
    for (var i = 0; i < 27; i++) {
        let cell = home + vec3i(i % 3, (i / 3) % 3, i / 9) - 1;
        let place = cell_place(cell);
        let name = cell_name(cell);
        let end = atomicLoad(&cells[place + 1]);
        for (var other = atomicLoad(&cells[place]); other < end && found < MOST_NEIGHBORS; other++) {
            if other == id.x || points[other].cell != name {
                continue;
            }
            let offset = position - point_at(other);
            let distance = length(offset);
            if distance >= settings.reach {
                continue;
            }
            found++;
            // A little extra at short distances keeps them from forming clumps.
            let closeness = density_kernel(distance * distance) / density_kernel(settled * settled);
            let extra = -CLUMPING * settings.reach * settings.reach * pow(closeness, 4.0);
            moved += (lambda + corrections[other].lambda + extra) * push_kernel(offset, distance);
        }
    }
    moved /= settings.rest_density;
    moved *= min(1.0, 0.25 * settings.spacing / max(length(moved), 1e-9));
    corrections[id.x].x = moved.x;
    corrections[id.x].y = moved.y;
    corrections[id.x].z = moved.z;
}

@compute @workgroup_size(64)
fn cs_apply(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= atomicLoad(&counts.alive) {
        return;
    }
    let correction = corrections[id.x];
    var position = point_at(id.x) + vec3f(correction.x, correction.y, correction.z);
    let start = sorted[id.x].position;
    let radius = 0.5 * settings.spacing;
    for (var i = 0u; i < solids.count; i++) {
        position += push_out(solids.all[solids.near[i]], start, position, radius);
    }
    points[id.x].x = position.x;
    points[id.x].y = position.y;
    points[id.x].z = position.z;
}

fn add_stain(particle: Particle, solid_place: u32, position: vec3f, radius: f32, along: vec3f) {
    let solid = solids.all[solid_place];
    var stain: Stain;
    stain.position = rotate_back(solid.rotation, position - solid.position);
    stain.solid = solid_place | (solid.generation << 16);
    stain.normal = rotate_back(solid.rotation, particle.normal);
    stain.radius = radius;
    stain.along = rotate_back(solid.rotation, along);
    stain.liquid = particle.liquid;
    stain.time = settings.time;
    stain.seed = fract(particle.seed * 17.0 + settings.time * 3.7);
    // Each kind has its own half and replaces the oldest there. So water, of which there is a
    // lot, never washes away blood just because there are too many stains.
    let half = settings.max_stains / 2;
    if settings.liquids[particle.liquid].times.y > 1e6 {
        stains[atomicAdd(&counts.lasting, 1u) % half] = stain;
    } else {
        stains[half + atomicAdd(&counts.fading, 1u) % half] = stain;
    }
}

@compute @workgroup_size(64)
fn cs_finish(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= atomicLoad(&counts.alive) {
        return;
    }
    let dt = settings.gravity.w;
    var particle = sorted[id.x];
    let liquid = settings.liquids[particle.liquid];
    let arrival = particle.velocity;
    var position = point_at(id.x);
    var velocity = (position - particle.position) / dt;

    // Neighbors slow each other down, and hold on to each other.
    var difference = vec3f(0.0);
    var pull = vec3f(0.0);
    var weight = 0.0;
    var found = 0u;
    let home = cell_at(position);
    for (var i = 0; i < 27; i++) {
        let cell = home + vec3i(i % 3, (i / 3) % 3, i / 9) - 1;
        let place = cell_place(cell);
        let name = cell_name(cell);
        let end = atomicLoad(&cells[place + 1]);
        for (var other = atomicLoad(&cells[place]); other < end && found < MOST_NEIGHBORS; other++) {
            if other == id.x || points[other].cell != name {
                continue;
            }
            let near = point_at(other);
            let offset = near - position;
            let distance = length(offset);
            if distance >= settings.reach {
                continue;
            }
            found++;
            let kernel = density_kernel(distance * distance);
            weight += kernel;
            difference += kernel * ((near - sorted[other].position) / dt - velocity);
            // Together at large distances, apart at small ones.
            let x = distance / settings.reach;
            let force = select(4.0 * x * (1.0 - x) * (2.0 * x - 0.7), 0.0, x < 0.05);
            pull += offset / max(distance, 1e-6) * force;
        }
    }
    let mixing = 1.0 - exp(-mix(25.0, 240.0, liquid.density.w) * dt);
    velocity += difference / max(weight, 1.0) * mixing;
    let tension = pull * TENSION;
    velocity += tension * min(1.0, 15.0 / max(length(tension), 1e-6)) * dt;

    // Surfaces.
    let radius = 0.5 * settings.spacing;
    var closest = 0.35 * settings.spacing;
    var touched = 0u;
    var normal = vec3f(0.0);
    for (var i = 0u; i < solids.count; i++) {
        let place = solids.near[i];
        let solid = solids.all[place];
        let away = position - solid.position;
        if solid.kind != HALF_SPACE && length(away) > solid.reach + settings.spacing {
            continue;
        }
        let there = distance_to(solid, rotate_back(solid.rotation, away));
        if there.distance - radius < closest {
            closest = there.distance - radius;
            touched = place + 1;
            normal = rotate(solid.rotation, there.normal);
        }
    }
    if touched != 0 {
        let solid = solids.all[touched - 1];
        let stickiness = liquid.color.w;
        let moving = surface_velocity(solid, position);
        velocity -= moving;
        let speed = dot(velocity, normal);
        // A thin film holds on to the surface, but what hangs from it drips off.
        let holds = stickiness * (0.35 + 0.65 * particle.seed);
        if speed < holds {
            velocity -= normal * speed;
            position -= normal * max(closest, 0.0) * 0.5;
        }
        var sliding = velocity - normal * dot(velocity, normal);
        let lift = velocity - sliding;
        // Every bit of a surface is different: some drops run, others stay.
        let grip = mix(1.5, 10.0 + 90.0 * particle.seed * particle.seed, stickiness);
        sliding *= exp(-grip * dt);
        let crowded = saturate(f32(found) / 20.0);
        let still = stickiness * mix(0.11, 0.012, crowded) * (0.4 + particle.seed);
        if length(sliding) < still {
            sliding = vec3f(0.0);
        }
        velocity = sliding + lift + moving;

        particle.normal = normal;
        // There is a lot of what does not stick, such as water. There, a few large stains do,
        // which leaves room for others.
        let marks = particle.seed < mix(0.02, 1.0, stickiness);
        let width = settings.spacing * mix(2.2, 1.0, stickiness);
        let is_new = (particle.contact & ~RESTED) != touched;
        if is_new {
            particle.contact = touched;
            particle.settled = 0.0;
            particle.slid = 0.0;
            let impact = arrival - moving;
            let down = max(-dot(impact, normal), 0.0);
            let across = impact - normal * dot(impact, normal);
            // Drops that hit at an angle leave long stains, which are as large as round ones.
            let stretch = clamp(length(impact) / max(down, 0.05), 1.0, 5.0);
            let direction = normalize(across + vec3f(1e-5, 0.0, 0.0));
            let luck = random(particle.seed + settings.time);
            let size = width * (0.55 + 0.75 * luck * luck + min(down, 6.0) * 0.1);
            let place = position - normal * radius;
            if marks {
                add_stain(particle, touched - 1, place, size / sqrt(stretch), direction * stretch);
            }
            // Fast ones burst.
            let side = cross(normal, direction);
            let bits = select(0u, u32(clamp(down - 1.5, 0.0, 3.0)), stickiness > 0.5);
            for (var i = 0u; i < bits; i++) {
                let turn = 2.0 * PI * random(luck + 0.31 * f32(i));
                let way = direction * (cos(turn) + 0.6 * (stretch - 1.0)) + side * sin(turn);
                let far = size * (1.5 + 2.5 * random(luck + 0.17 * f32(i)));
                let bit = size * (0.12 + 0.2 * random(luck + 0.77 * f32(i)));
                add_stain(particle, touched - 1, place + normalize(way) * far, bit, way);
            }
        } else {
            particle.settled += dt;
            particle.slid += length(sliding) * dt;
            if marks && particle.slid > width && particle.seed < 0.5 {
                particle.slid = 0.0;
                let along = normalize(sliding + vec3f(1e-6, 0.0, 0.0)) * 1.6;
                let size = width * (0.6 + 0.6 * particle.seed);
                add_stain(particle, touched - 1, position - normal * radius, size, along);
            }
            if particle.settled > 1.5 && (particle.contact & RESTED) == 0 {
                particle.contact |= RESTED;
                if marks {
                    let along = vec3f(1.0, 0.0, 0.0);
                    // Puddles spread, single drops do not.
                    let size = width * mix(0.6 + 0.4 * particle.seed, 1.7, crowded);
                    add_stain(particle, touched - 1, position - normal * radius, size, along);
                }
            }
        }
    } else {
        particle.contact = 0;
        particle.settled = 0.0;
    }

    particle.position = position;
    particle.velocity = velocity;
    particles[id.x] = particle;
}
