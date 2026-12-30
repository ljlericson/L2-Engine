// Moves the vertices of a mesh along with its bones, before anything is drawn.

// The same data as the attributes in `mesh.wgsl`, without gaps: position, normal, uv.
struct Vertex {
    data: array<f32, 8>,
}

// Mirrors `VertexSkin` in `mesh.rs`.
struct VertexSkin {
    // Two in each number.
    bones: array<u32, 2>,
    weights: array<f32, 4>,
}

// Mirrors `JobRaw` in `skinning.rs`.
struct Job {
    first_bone: u32,
    bone_count: u32,
    first_vertex: u32,
    vertex_count: u32,
}

@group(0) @binding(0) var<uniform> job: Job;
@group(0) @binding(1) var<storage, read> bones: array<mat4x4f>;
@group(0) @binding(2) var<storage, read_write> results: array<Vertex>;

@group(1) @binding(0) var<storage, read> vertices: array<Vertex>;
@group(1) @binding(1) var<storage, read> skins: array<VertexSkin>;

@compute @workgroup_size(64)
fn cs_skin(
    @builtin(global_invocation_id) id: vec3u,
    @builtin(num_workgroups) groups: vec3u,
) {
    // Large meshes need more than one row of workgroups.
    let index = id.y * groups.x * 64 + id.x;
    if index >= job.vertex_count {
        return;
    }
    let skin = skins[index];
    var matrix = mat4x4f();
    for (var i = 0u; i < 4; i++) {
        let bone = (skin.bones[i / 2] >> (16 * (i % 2))) & 0xffff;
        matrix += bones[job.first_bone + min(bone, job.bone_count - 1)] * skin.weights[i];
    }

    let vertex = vertices[index].data;
    let position = (matrix * vec4f(vertex[0], vertex[1], vertex[2], 1.0)).xyz;
    // Like `normal_matrix` in `renderer.rs`.
    let turn = mat3x3f(
        cross(matrix[1].xyz, matrix[2].xyz),
        cross(matrix[2].xyz, matrix[0].xyz),
        cross(matrix[0].xyz, matrix[1].xyz),
    );
    let side = select(1.0, -1.0, dot(matrix[0].xyz, turn[0]) < 0.0);
    let normal = side * (turn * vec3f(vertex[3], vertex[4], vertex[5]));
    results[job.first_vertex + index].data = array<f32, 8>(
        position.x, position.y, position.z,
        normal.x, normal.y, normal.z,
        vertex[6], vertex[7],
    );
}
