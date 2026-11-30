//! Tests of `merge_receivers`: the receiver attribute, the triangle-ID fallback, transforms,
//! optional attributes, refusals, and that every triangle still finds its own baked record.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{MeshVertexAttribute, VertexAttributeValues};

use super::*;
use crate::baked_lighting::layout::{BakedBuffers, ReceiverInput, SceneInput};
use crate::shared::BakeId;

fn quad() -> Mesh {
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ],
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 0.0, 1.0]; 4])
    .with_inserted_attribute(
        Mesh::ATTRIBUTE_UV_0,
        vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
    )
    .with_inserted_indices(Indices::U32(vec![0, 1, 2, 2, 1, 3]))
}

fn part(mesh: &Mesh, tag: u32) -> MergePart<'_> {
    MergePart {
        mesh,
        transform: Affine3A::IDENTITY,
        tag,
    }
}

fn indices(mesh: &Mesh) -> Vec<u32> {
    match mesh.indices() {
        Some(Indices::U32(indices)) => indices.clone(),
        other => panic!("expected U32 indices, got {other:?}"),
    }
}

fn receivers(mesh: &Mesh) -> Vec<[u32; 2]> {
    match mesh.attribute(ATTRIBUTE_RECEIVER) {
        Some(VertexAttributeValues::Uint32x2(values)) => values.clone(),
        other => panic!("receivers are missing: {other:?}"),
    }
}

fn triangle_ids(mesh: &Mesh) -> Vec<u32> {
    match mesh.attribute(ATTRIBUTE_TRIANGLE_ID) {
        Some(VertexAttributeValues::Uint32(values)) => values.clone(),
        other => panic!("triangle IDs are missing: {other:?}"),
    }
}

fn floats<const N: usize>(mesh: &Mesh, attribute: MeshVertexAttribute) -> Vec<[f32; N]> {
    let values = mesh.attribute(attribute.id).expect("the attribute");
    let rows: Vec<Vec<f32>> = match values {
        VertexAttributeValues::Float32x2(v) => v.iter().map(|c| c.to_vec()).collect(),
        VertexAttributeValues::Float32x3(v) => v.iter().map(|c| c.to_vec()).collect(),
        VertexAttributeValues::Float32x4(v) => v.iter().map(|c| c.to_vec()).collect(),
        other => panic!("not floats: {other:?}"),
    };
    rows.iter()
        .map(|row| row.as_slice().try_into().expect("the width"))
        .collect()
}

fn near(a: Vec3, b: Vec3) -> bool {
    a.distance(b) < 1e-5
}

#[test]
fn parts_keep_their_own_records_in_draw_order() {
    let (a, b) = (quad(), quad());
    let merged = merge_receivers(&[part(&a, 3), part(&b, 5)], false).unwrap();
    let receivers = receivers(&merged);
    assert_eq!(receivers.len(), 8);
    assert!(receivers[..4].iter().all(|r| *r == [3, 0]));
    assert!(receivers[4..].iter().all(|r| *r == [5, 2]));
    let indices = indices(&merged);
    assert_eq!(indices.len(), 12);
    // The second part's triangles index its own, appended vertices.
    assert!(indices[6..].iter().all(|&i| (4..8).contains(&i)));
    assert!(indices[..6].iter().all(|&i| i < 4));
}

#[test]
fn the_triangle_id_fallback_numbers_each_part_from_zero() {
    let (a, b) = (quad(), quad());
    let merged = merge_receivers(&[part(&a, 3), part(&b, 5)], true).unwrap();
    assert!(merged.indices().is_none());
    assert_eq!(merged.count_vertices(), 12);
    assert_eq!(triangle_ids(&merged), [0, 0, 0, 1, 1, 1, 0, 0, 0, 1, 1, 1]);
    let receivers = receivers(&merged);
    assert!(receivers[..6].iter().all(|r| *r == [3, 0]));
    assert!(receivers[6..].iter().all(|r| *r == [5, 0]));
}

#[test]
fn transforms_move_positions_and_normals() {
    let mut mesh = quad();
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_NORMAL,
        vec![Vec3::new(1.0, 1.0, 0.0).normalize().to_array(); 4],
    );
    let transform = Affine3A::from_scale_rotation_translation(
        Vec3::new(2.0, 1.0, 1.0),
        Quat::IDENTITY,
        Vec3::new(10.0, 20.0, 30.0),
    );
    let parts = [MergePart {
        mesh: &mesh,
        transform,
        tag: 1,
    }];
    let merged = merge_receivers(&parts, false).unwrap();
    let positions = floats::<3>(&merged, Mesh::ATTRIBUTE_POSITION);
    assert!(near(Vec3::from(positions[1]), Vec3::new(12.0, 20.0, 30.0)));
    // A normal goes through the inverse transpose: squashing x does not tilt it towards x.
    let expected = Vec3::new(0.5, 1.0, 0.0).normalize();
    for normal in floats::<3>(&merged, Mesh::ATTRIBUTE_NORMAL) {
        assert!(near(Vec3::from(normal), expected), "{normal:?}");
    }
}

#[test]
fn a_mirrored_part_keeps_its_facing() {
    let mesh = quad();
    for scale in [
        Vec3::ONE,
        Vec3::new(-1.0, 1.0, 1.0),
        Vec3::new(1.0, 2.0, -3.0),
    ] {
        let transform = Affine3A::from_scale_rotation_translation(
            scale,
            Quat::from_rotation_y(0.7),
            Vec3::new(1.0, 2.0, 3.0),
        );
        let parts = [MergePart {
            mesh: &mesh,
            transform,
            tag: 1,
        }];
        for ids in [false, true] {
            let merged = merge_receivers(&parts, ids).unwrap();
            let positions = floats::<3>(&merged, Mesh::ATTRIBUTE_POSITION);
            let normals = floats::<3>(&merged, Mesh::ATTRIBUTE_NORMAL);
            let corners: Vec<usize> = if ids {
                (0..6).collect()
            } else {
                indices(&merged).iter().map(|&i| i as usize).collect()
            };
            for triangle in corners.chunks(3) {
                let p = |k: usize| Vec3::from(positions[triangle[k]]);
                let facing = (p(1) - p(0)).cross(p(2) - p(0));
                let normal = Vec3::from(normals[triangle[0]]);
                assert!(
                    facing.dot(normal) > 0.0,
                    "{scale} {ids}: {facing} vs {normal}"
                );
            }
        }
    }
}

#[test]
fn tangents_follow_the_transform_and_flip_w_when_mirrored() {
    let mesh =
        quad().with_inserted_attribute(Mesh::ATTRIBUTE_TANGENT, vec![[1.0, 0.0, 0.0, 1.0]; 4]);
    for (scale, w) in [(Vec3::splat(2.0), 1.0), (Vec3::new(-2.0, 2.0, 2.0), -1.0)] {
        let transform = Affine3A::from_scale_rotation_translation(
            scale,
            Quat::from_rotation_z(core::f32::consts::FRAC_PI_2),
            Vec3::ZERO,
        );
        let parts = [MergePart {
            mesh: &mesh,
            transform,
            tag: 1,
        }];
        let merged = merge_receivers(&parts, false).unwrap();
        for tangent in floats::<4>(&merged, Mesh::ATTRIBUTE_TANGENT) {
            let direction = Vec3::new(tangent[0], tangent[1], tangent[2]);
            let expected = (transform.matrix3 * Vec3::X).normalize();
            assert!(near(direction, expected), "{tangent:?}");
            assert_eq!(tangent[3], w);
        }
    }
}

#[test]
fn missing_colors_are_white_and_missing_lightmap_uvs_copy_uv0() {
    let full = quad()
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.2, 0.3, 0.4, 0.5]; 4])
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, vec![[0.5, 0.5]; 4]);
    let mut plain = quad();
    plain.insert_attribute(
        Mesh::ATTRIBUTE_UV_0,
        vec![[0.1, 0.2], [0.3, 0.4], [0.5, 0.6], [0.7, 0.8]],
    );
    let bare = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 3])
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 0.0, 1.0]; 3]);
    let merged =
        merge_receivers(&[part(&full, 1), part(&plain, 2), part(&bare, 3)], false).unwrap();
    let colors = floats::<4>(&merged, Mesh::ATTRIBUTE_COLOR);
    assert_eq!(colors[0], [0.2, 0.3, 0.4, 0.5]);
    assert!(colors[4..].iter().all(|c| *c == [1.0; 4]));
    let uv0 = floats::<2>(&merged, Mesh::ATTRIBUTE_UV_0);
    let uv1 = floats::<2>(&merged, Mesh::ATTRIBUTE_UV_1);
    assert_eq!(uv1[0], [0.5, 0.5]);
    assert_eq!(
        uv1[4..8],
        uv0[4..8],
        "the lightmap UV the shader would have used"
    );
    assert!(uv0[8..].iter().all(|uv| *uv == [0.0, 0.0]));
}

#[test]
fn colors_in_any_supported_format_become_float4() {
    // `Mesh` only takes Float32x4 colors itself; the other formats are read the same way.
    let read = |values| colors(&values, "color").unwrap();
    let rgb = VertexAttributeValues::Float32x3(vec![[0.1, 0.2, 0.3]]);
    assert_eq!(read(rgb), [[0.1, 0.2, 0.3, 1.0]]);
    let bytes = VertexAttributeValues::Unorm8x4(vec![[255, 0, 51, 255]]);
    assert_eq!(read(bytes), [[1.0, 0.0, 0.2, 1.0]]);
    let floats = VertexAttributeValues::Float32x4(vec![[0.1, 0.2, 0.3, 0.4]]);
    assert_eq!(read(floats), [[0.1, 0.2, 0.3, 0.4]]);
    let words = VertexAttributeValues::Uint32(vec![1]);
    assert_eq!(
        colors(&words, "color"),
        Err(MergeError::Unsupported("color"))
    );
}

#[test]
fn mixed_tangents_and_skins_are_refused() {
    let tangents =
        quad().with_inserted_attribute(Mesh::ATTRIBUTE_TANGENT, vec![[1.0, 0.0, 0.0, 1.0]; 4]);
    let plain = quad();
    assert_eq!(
        merge_receivers(&[part(&tangents, 1), part(&plain, 2)], false).unwrap_err(),
        MergeError::MixedTangents
    );
    assert!(merge_receivers(&[part(&tangents, 1), part(&tangents, 2)], false).is_ok());

    let skinned = quad()
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_JOINT_INDEX,
            VertexAttributeValues::Uint16x4(vec![[0; 4]; 4]),
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_JOINT_WEIGHT,
            vec![[1.0f32, 0.0, 0.0, 0.0]; 4],
        );
    let error = merge_receivers(&[part(&plain, 1), part(&skinned, 2)], false).unwrap_err();
    assert!(matches!(error, MergeError::Unsupported(_)), "{error:?}");
    assert!(!accepts_merge(&skinned));
    assert!(accepts_merge(&plain));
}

#[test]
fn meshes_that_are_not_plain_triangle_lists_are_refused() {
    let lines = Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 2])
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 0.0, 1.0]; 2]);
    let flat = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 3]);
    let broken = quad().with_inserted_indices(Indices::U32(vec![0, 1, 9]));
    assert_eq!(
        merge_receivers(&[part(&lines, 1)], false).unwrap_err(),
        MergeError::NotTriangleList
    );
    assert_eq!(
        merge_receivers(&[part(&flat, 1)], false).unwrap_err(),
        MergeError::MissingNormals
    );
    assert!(matches!(
        merge_receivers(&[part(&broken, 1)], false).unwrap_err(),
        MergeError::Unsupported(_)
    ));
    assert_eq!(merge_receivers(&[], false).unwrap_err(), MergeError::Empty);
    assert!(!accepts_merge(&lines) && !accepts_merge(&flat) && !accepts_merge(&broken));
}

/// A receiver whose triangle `k` has the header bounds `[tag, k, 0]`, so a lookup shows which
/// record it landed on. Layout as the bake writes it: `4n` header words, then one light-count
/// word per triangle.
fn receiver_words(tag: u32, triangles: u32) -> Vec<u32> {
    let mut words = Vec::new();
    for k in 0..triangles {
        words.extend([4 * triangles + k, tag, k, 0]);
    }
    words.extend((0..triangles).map(|k| 100 * tag + k));
    words
}

/// The shader's `receiver(tag)` and the header read of `load_triangle`: the bounds words and
/// light-count word of triangle `primitive`, or `None` for an unbaked tag or unknown primitive.
fn load_header(buffers: &BakedBuffers, tag: u32, primitive: u32) -> Option<[u32; 4]> {
    let record = buffers.record(tag)?;
    let (base, count) = (record[0], record[2]);
    if primitive >= count {
        return None;
    }
    let header = (base + primitive * 4) as usize;
    let light_data = (base + buffers.triangles[header]) as usize;
    Some([
        buffers.triangles[header + 1],
        buffers.triangles[header + 2],
        buffers.triangles[header + 3],
        buffers.triangles[light_data],
    ])
}

#[test]
fn a_merge_reproduces_each_parts_shadow_lookup() {
    // Receiver 1 has one triangle, receiver 2 has two, receiver 3 has two.
    let one = receiver_words(1, 1);
    let two = receiver_words(2, 2);
    let three = receiver_words(3, 2);
    let buffers = BakedBuffers::build(
        [(10, 1, &one), (20, 2, &two), (30, 3, &three)].map(|(id, hash, words)| ReceiverInput {
            id: BakeId(id),
            content_hash: hash,
            resolution: 8,
            triangles: words,
            occludes: true,
        }),
        SceneInput::default(),
    );
    let single = quad().with_inserted_indices(Indices::U32(vec![0, 1, 2]));
    let (a, b, c) = (single, quad(), quad());
    let mirror = Affine3A::from_scale(Vec3::new(-1.0, 1.0, 1.0));
    let parts = [
        part(&a, 1),
        part(&b, 2),
        MergePart {
            transform: mirror,
            ..part(&c, 3)
        },
    ];
    let sources = [(&a, 1u32), (&b, 2), (&c, 3)];

    let buffers = &buffers;
    for ids in [false, true] {
        let merged = merge_receivers(&parts, ids).unwrap();
        let receivers = receivers(&merged);
        let ids_attribute = ids.then(|| triangle_ids(&merged));
        let corners: Vec<usize> = if ids {
            (0..merged.count_vertices()).collect()
        } else {
            indices(&merged).iter().map(|&i| i as usize).collect()
        };
        // The shader's selection for the merged mesh's triangle `global`.
        let found: Vec<_> = corners
            .chunks(3)
            .enumerate()
            .map(|(global, triangle)| {
                let r = receivers[triangle[0]];
                let primitive = match &ids_attribute {
                    Some(ids) => ids[triangle[0]],
                    None => global as u32,
                };
                load_header(buffers, r[0], primitive - r[1])
            })
            .collect();
        let expected: Vec<_> = sources
            .iter()
            .flat_map(|(mesh, tag)| {
                (0..mesh.indices().unwrap().len() as u32 / 3)
                    .map(move |k| load_header(buffers, *tag, k))
            })
            .collect();
        assert_eq!(found.len(), 5);
        assert_eq!(found, expected, "triangle IDs: {ids}");
        assert!(found.iter().all(Option::is_some));
        assert_eq!(found[1], Some([2, 0, 0, 200]));
    }
}
